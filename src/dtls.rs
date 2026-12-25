//! The encrypted connection a Hue Bridge takes fast light changes over: DTLS 1.2 with a key both sides know from
//! pairing (TLS_PSK_WITH_AES_128_GCM_SHA256). Only what that needs: one way of encrypting, messages that fit in one
//! packet, and after the greeting nothing is read. The encrypting itself is done by Windows.
use crate::util::{random, Res};
use sha2::{Digest, Sha256};
use std::net::UdpSocket;
use std::time::{Duration, Instant};
use windows::Win32::Security::Cryptography::*;

const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const CHANGE: u8 = 20;
const DATA: u8 = 23;
const SUITE: [u8; 2] = [0x00, 0xA8];
const VERSION: [u8; 2] = [0xFE, 0xFD];
const AGAIN: Duration = Duration::from_millis(400); // packets can be lost, so what got no answer is sent again
const TRIES: usize = 6;

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut pad = [0u8; 64]; // every key here is shorter than this
    pad[..key.len()].copy_from_slice(key);
    let mut inner = Sha256::new_with_prefix(pad.map(|b| b ^ 0x36));
    for part in parts { inner.update(part); }
    Sha256::new_with_prefix(pad.map(|b| b ^ 0x5C)).chain_update(inner.finalize()).finalize().into()
}

/// As many secret bytes as asked for, the way TLS 1.2 makes them (RFC 5246, 5).
fn stretch(secret: &[u8], label: &str, seed: &[u8], length: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut a = hmac(secret, &[label.as_bytes(), seed]);
    while out.len() < length {
        out.extend(hmac(secret, &[&a, label.as_bytes(), seed]));
        a = hmac(secret, &[&a]);
    }
    out.truncate(length);
    out
}

/// One direction's key, and the fixed part of its numbers used once.
struct Cipher { key: BCRYPT_KEY_HANDLE, fixed: [u8; 4] }
unsafe impl Send for Cipher {}
impl Drop for Cipher { fn drop(&mut self) { let _ = unsafe { BCryptDestroyKey(self.key) }; } }
impl Cipher {
    fn new(key: &[u8], fixed: &[u8]) -> Res<Cipher> {
        let mut handle = BCRYPT_KEY_HANDLE::default();
        unsafe { BCryptGenerateSymmetricKey(BCRYPT_AES_GCM_ALG_HANDLE, &mut handle, None, key, 0) }.ok().map_err(|_| "Windows refused the key")?;
        Ok(Cipher { key: handle, fixed: fixed.try_into().map_err(|_| "Wrong key length")? })
    }

    /// `number` is the epoch and the place in the row; `once` is never the same twice with one key.
    fn work(&self, lock: bool, kind: u8, number: [u8; 8], once: &[u8], text: &[u8], tag: &mut [u8; 16]) -> Res<Vec<u8>> {
        let mut nonce = [&self.fixed[..], once].concat();
        let mut about = [&number[..], &[kind], &VERSION, &(text.len() as u16).to_be_bytes()].concat();
        let info = BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
            cbSize: size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>() as u32, dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
            pbNonce: nonce.as_mut_ptr(), cbNonce: nonce.len() as u32, pbAuthData: about.as_mut_ptr(), cbAuthData: about.len() as u32,
            pbTag: tag.as_mut_ptr(), cbTag: 16, ..Default::default()
        };
        let (mut out, mut size) = (vec![0; text.len()], 0);
        let info = Some(&info as *const _ as *const core::ffi::c_void);
        let done = unsafe {
            if lock { BCryptEncrypt(self.key, Some(text), info, None, Some(&mut out), &mut size, BCRYPT_FLAGS(0)) }
            else { BCryptDecrypt(self.key, Some(text), info, None, Some(&mut out), &mut size, BCRYPT_FLAGS(0)) }
        };
        done.ok().map_err(|_| "The encryption does not fit")?;
        Ok(out)
    }
    fn lock(&self, kind: u8, number: [u8; 8], text: &[u8]) -> Res<Vec<u8>> {
        let mut tag = [0; 16];
        let out = self.work(true, kind, number, &number, text, &mut tag)?; // the place in the row is as good as any
        Ok([&number[..], &out, &tag].concat())
    }
    fn open(&self, kind: u8, number: [u8; 8], body: &[u8]) -> Res<Vec<u8>> {
        if body.len() < 24 { return Err("Too short".into()); }
        let (once, rest) = body.split_at(8);
        let (text, tag) = rest.split_at(rest.len() - 16);
        let mut tag = <[u8; 16]>::try_from(tag).unwrap_or_default();
        self.work(false, kind, number, once, text, &mut tag)
    }
}

/// One message of the greeting, whole and in one piece.
fn message(kind: u8, number: u16, body: &[u8]) -> Vec<u8> {
    let length = &(body.len() as u32).to_be_bytes()[1..];
    [&[kind], length, &number.to_be_bytes(), &[0, 0, 0], length, body].concat()
}

/// The records in a packet: kind, number (which starts with the epoch) and contents. Anything that does not add up ends the list.
fn records(packet: &[u8]) -> Vec<(u8, [u8; 8], &[u8])> {
    let (mut out, mut rest) = (Vec::new(), packet);
    while rest.len() >= 13 {
        let length = u16::from_be_bytes([rest[11], rest[12]]) as usize;
        let Some(body) = rest.get(13..13 + length) else { break };
        out.push((rest[0], rest[3..11].try_into().unwrap_or_default(), body));
        rest = &rest[13 + length..];
    }
    out
}

/// The greeting messages in a record: kind, number, and the message with its head.
fn messages(record: &[u8]) -> Vec<(u8, u16, &[u8])> {
    let (mut out, mut rest) = (Vec::new(), record);
    let three = |b: &[u8]| u32::from_be_bytes([0, b[0], b[1], b[2]]) as usize;
    while rest.len() >= 12 {
        let (length, piece) = (three(&rest[1..4]), three(&rest[9..12]));
        if length != piece || rest.len() < 12 + length { break; } // in pieces: none that we need is that long
        out.push((rest[0], u16::from_be_bytes([rest[4], rest[5]]), &rest[..12 + length]));
        rest = &rest[12 + length..];
    }
    out
}

/// Whether the bridge's whole answer is there: from its hello (2) to the word that it is done (14), with all in between. They may come
/// in several packets, and one that was lost comes again when we ask again.
fn whole(found: &[(u8, u16, Vec<u8>)]) -> bool {
    let number = |what: u8| found.iter().find(|(kind, ..)| *kind == what).map(|(_, number, _)| *number);
    let (Some(first), Some(last)) = (number(2), number(14)) else { return false };
    (first..=last).all(|n| found.iter().any(|(_, number, _)| *number == n))
}

pub struct Dtls { socket: UdpSocket, next: [u64; 2], lock: Option<Cipher> } // next: how many records were sent in each epoch

impl Dtls {
    /// `who` is the name that goes with `key`.
    pub fn connect(ip: &str, port: u16, who: &str, key: &[u8]) -> Res<Dtls> {
        let silent = |_| "The bridge did not take the fast connection";
        if key.is_empty() || key.len() > 32 { return Err("The key for the fast connection is missing".into()); }
        let socket = UdpSocket::bind("0.0.0.0:0").map_err(silent)?;
        socket.connect((ip, port)).map_err(silent)?;
        let mut me = Dtls { socket, next: [0, 0], lock: None };

        // Hello, and again with the cookie that shows the bridge we are where we say.
        let mine: [u8; 32] = random(32).try_into().map_err(|_| "No random numbers")?;
        let hello = |cookie: &[u8]| [&VERSION[..], &mine, &[0, cookie.len() as u8], cookie, &[0, 2], &SUITE, &[1, 0]].concat();
        let mut sent = message(1, 0, &hello(&[]));
        let mut heard = me.ask(&[(HANDSHAKE, 0, sent.clone())], |found| found.iter().any(|(kind, ..)| *kind == 3) || whole(found))?;
        if let Some((_, _, ask)) = heard.iter().find(|(kind, ..)| *kind == 3) {
            let cookie = ask.get(15..).filter(|c| c.len() == ask[14] as usize).ok_or("The bridge's answer does not fit")?;
            sent = message(1, 1, &hello(cookie));
            heard = me.ask(&[(HANDSHAKE, 0, sent.clone())], whole)?;
        }
        heard.retain(|(kind, ..)| *kind != 3);
        heard.sort_by_key(|(_, number, _)| *number);

        let answer = heard.iter().find(|(kind, ..)| *kind == 2).map(|(.., m)| &m[12..]).ok_or("The bridge's answer does not fit")?;
        let theirs = answer.get(2..34).ok_or("The bridge's answer does not fit")?;
        let suite = answer.get(34).and_then(|n| answer.get(35 + *n as usize..37 + *n as usize));
        if suite != Some(&SUITE[..]) { return Err("The bridge wants another encryption".into()); }

        // Both sides make the same keys from the key they know and the two random numbers.
        let half = [&(key.len() as u16).to_be_bytes()[..], &vec![0; key.len()]].concat();
        let shared = [&half[..], &(key.len() as u16).to_be_bytes(), key].concat();
        let master = stretch(&hmac_key(&shared), "master secret", &[&mine[..], theirs].concat(), 48);
        let keys = stretch(&master, "key expansion", &[theirs, &mine[..]].concat(), 40);
        let open = Cipher::new(&keys[16..32], &keys[36..40])?;
        me.lock = Some(Cipher::new(&keys[..16], &keys[32..36])?);

        let mut said = Sha256::new_with_prefix(&sent);
        for (.., m) in &heard { said.update(m); }
        let number = u16::from_be_bytes([sent[4], sent[5]]) + 1;
        let name = message(16, number, &[&(who.len() as u16).to_be_bytes()[..], who.as_bytes()].concat());
        said.update(&name);
        let proof = stretch(&master, "client finished", &said.clone().finalize(), 12);
        let last = message(20, number + 1, &proof);
        said.update(&last);
        let wanted = stretch(&master, "server finished", &said.finalize(), 12);

        me.greet(&[(HANDSHAKE, 0, name), (CHANGE, 0, vec![1]), (HANDSHAKE, 1, last)], |packet| {
            for (kind, number, body) in records(packet) {
                let epoch = number[1];
                if kind == ALERT && epoch == 0 { return Err("The bridge refused the key for the fast connection".into()); }
                if kind != HANDSHAKE || epoch != 1 { continue; }
                let proof = open.open(HANDSHAKE, number, body)?;
                return if proof.get(12..) == Some(&wanted[..]) { Ok(Some(())) } else { Err("This is not the bridge that was paired".into()) };
            }
            Ok(None)
        })?;
        let _ = me.socket.set_nonblocking(true);
        Ok(me)
    }

    /// Sends the messages until what comes back is enough, and gives each message that came, once.
    fn ask(&mut self, flight: &[(u8, usize, Vec<u8>)], enough: impl Fn(&[(u8, u16, Vec<u8>)]) -> bool) -> Res<Vec<(u8, u16, Vec<u8>)>> {
        let mut found: Vec<(u8, u16, Vec<u8>)> = Vec::new();
        self.greet(flight, |packet| {
            for (kind, number, body) in records(packet) {
                let epoch = number[1];
                if kind == ALERT && epoch == 0 { return Err("The bridge refused the fast connection".into()); }
                if kind != HANDSHAKE || epoch != 0 { continue; }
                for (kind, number, m) in messages(body) {
                    if !found.iter().any(|(k, n, _)| (*k, *n) == (kind, number)) { found.push((kind, number, m.to_vec())); }
                }
            }
            Ok(enough(&found).then(|| std::mem::take(&mut found)))
        })
    }

    fn greet<T>(&mut self, flight: &[(u8, usize, Vec<u8>)], mut hear: impl FnMut(&[u8]) -> Res<Option<T>>) -> Res<T> {
        let mut buffer = [0; 2048];
        for _ in 0..TRIES {
            for (kind, epoch, body) in flight { self.record(*kind, *epoch, body)?; }
            let until = Instant::now() + AGAIN;
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() { break; }
                let _ = self.socket.set_read_timeout(Some(left));
                let Ok(size) = self.socket.recv(&mut buffer) else { continue };
                if let Some(answer) = hear(&buffer[..size])? { return Ok(answer); }
            }
        }
        Err("The bridge did not take the fast connection".into())
    }

    fn record(&mut self, kind: u8, epoch: usize, body: &[u8]) -> Res<()> {
        let number = ((epoch as u64) << 48 | self.next[epoch]).to_be_bytes();
        self.next[epoch] += 1;
        let locked;
        let body = if epoch == 1 { locked = self.lock.as_ref().ok_or("No key yet")?.lock(kind, number, body)?; &locked } else { body };
        let packet = [&[kind], &VERSION[..], &number, &(body.len() as u16).to_be_bytes(), body].concat();
        self.socket.send(&packet).map(|_| ()).map_err(|_| "The bridge is gone".into())
    }

    /// One packet, which may be lost: the next one has newer colours anyway.
    pub fn send(&mut self, body: &[u8]) -> Res<()> { self.record(DATA, 1, body) }
}

impl Drop for Dtls {
    fn drop(&mut self) { if self.lock.is_some() { let _ = self.record(ALERT, 1, &[1, 0]); } } // says goodbye
}

/// A key longer than one block is used through its hash.
fn hmac_key(key: &[u8]) -> Vec<u8> { if key.len() > 64 { Sha256::digest(key).to_vec() } else { key.to_vec() } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_the_keys_as_everyone_does() {
        // A well-known example for TLS 1.2 with SHA-256.
        let hex = |s: &str| (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let out = stretch(&hex("9bbe436ba940f017b17652849a71db35"), "test label", &hex("a0ba9f936cda311827a6f796ffd5198c"), 100);
        assert_eq!(out[..16], hex("e3f229ba727be17b8d122620557cd453")[..]);
        assert_eq!(out.len(), 100);
    }

    #[test]
    fn locks_and_opens() {
        let cipher = Cipher::new(&[7; 16], &[1, 2, 3, 4]).unwrap();
        let number = [0, 1, 0, 0, 0, 0, 0, 9];
        let mut locked = cipher.lock(DATA, number, b"colours").unwrap();
        assert_eq!(cipher.open(DATA, number, &locked).unwrap(), b"colours");
        assert!(cipher.open(ALERT, number, &locked).is_err(), "what it is belongs to it");
        assert!(cipher.open(DATA, [0, 1, 0, 0, 0, 0, 0, 8], &locked).is_err(), "and its place in the row");
        locked[9] ^= 1;
        assert!(cipher.open(DATA, number, &locked).is_err(), "a changed message is refused");
    }

    #[test]
    fn an_answer_with_a_part_lost_is_not_whole() {
        let heard = |all: &[(u8, u16)]| whole(&all.iter().map(|(kind, number)| (*kind, *number, Vec::new())).collect::<Vec<_>>());
        assert!(heard(&[(2, 1), (14, 2)]) && heard(&[(14, 3), (12, 2), (2, 1)]), "in any order");
        assert!(!heard(&[(14, 2)]) && !heard(&[(2, 1)]) && !heard(&[(2, 1), (14, 3)]) && !heard(&[]));
    }

    /// Against a program that others wrote: start `openssl s_server -dtls1_2 -accept 127.0.0.1:2199 -nocert -psk_identity lamp
    /// -psk 00112233445566778899aabbccddeeff -cipher PSK-AES128-GCM-SHA256 -quiet < /dev/null`, then `cargo test openssl -- --ignored`.
    #[test]
    #[ignore]
    fn talks_with_openssl() {
        let key: Vec<u8> = (0..16).map(|i| i * 17).collect();
        let mut link = Dtls::connect("127.0.0.1", 2199, "lamp", &key).unwrap();
        for n in 0..5 { link.send(format!("colours {n}\n").as_bytes()).unwrap(); std::thread::sleep(Duration::from_millis(40)); }
        drop(link);
        std::thread::sleep(Duration::from_millis(600));
        assert!(Dtls::connect("127.0.0.1", 2199, "lamp", &[9; 16]).is_err(), "another key");
    }

    #[test]
    fn damaged_packets_are_only_ignored() {
        for n in 0..3000u32 {
            let bytes: Vec<u8> = (0..n % 90).map(|i| (n.wrapping_mul(2654435761).rotate_left(i) ^ i) as u8).collect();
            for (_, _, body) in records(&bytes) { messages(body); }
            messages(&bytes);
        }
    }
}
