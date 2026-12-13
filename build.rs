//! Gives the program its icon, its name in Task Manager and its version. Windows reads these from resources, and as they are
//! simple to write, no resource compiler is needed.
use std::{env, fs, path::Path};

const ICON: &str = "logo/kblys.ico";

fn words(text: &str) -> Vec<u8> { text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect() }
fn pad(all: &mut Vec<u8>) { while all.len() % 4 != 0 { all.push(0); } }

/// One resource with a number as its type and as its name.
fn resource(kind: u16, name: u16, data: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    for n in [data.len() as u32, 32] { all.extend(n.to_le_bytes()); }
    for n in [0xFFFF, kind, 0xFFFF, name] { all.extend(n.to_le_bytes()); }
    all.extend(0u32.to_le_bytes());
    for n in [0x1030u16, 0x409] { all.extend(n.to_le_bytes()); } // how it is kept in memory, and English
    all.extend([0; 8]);
    all.extend(data);
    pad(&mut all);
    all
}

/// A part of the version information: its length, the length of its value, whether that is text, its name, the value, and the parts in it.
fn part(name: &str, value: &[u8], text: bool, inside: &[Vec<u8>]) -> Vec<u8> {
    let mut all = vec![0, 0];
    all.extend((if text { value.len() / 2 } else { value.len() } as u16).to_le_bytes());
    all.extend((text as u16).to_le_bytes());
    all.extend(words(name));
    pad(&mut all);
    all.extend(value);
    for one in inside { pad(&mut all); all.extend(one); }
    let length = all.len() as u16;
    all[..2].copy_from_slice(&length.to_le_bytes());
    all
}

fn version(number: &str) -> Vec<u8> {
    let n: Vec<u32> = number.split('.').map(|p| p.parse().unwrap()).collect();
    let (high, low) = (n[0] << 16 | n[1], n[2] << 16);
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
    let said: Vec<Vec<u8>> = [("FileDescription", "KB.Setup"), ("ProductName", "KB.Setup"), ("FileVersion", number), ("ProductVersion", number), ("OriginalFilename", "KB.Setup.exe")]
        .iter().map(|(name, value)| part(name, &words(value), true, &[])).collect();
    part("VS_VERSION_INFO", &fixed, false, &[
        part("StringFileInfo", &[], true, &[part("040904B0", &[], true, &said)]),
        part("VarFileInfo", &[], true, &[part("Translation", &[0x09, 0x04, 0xB0, 0x04], false, &[])]),
    ])
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let file = fs::read(ICON).unwrap();
    let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let count = file[4] as usize;
    let mut all = resource(0, 0, &[]); // how such a file begins
    let mut group = file[..6].to_vec();
    for i in 0..count {
        let entry = 6 + i * 16;
        all.extend(resource(3, i as u16 + 1, &file[number(entry + 12)..number(entry + 12) + number(entry + 8)]));
        group.extend(&file[entry..entry + 12]);
        group.extend((i as u16 + 1).to_le_bytes());
    }
    all.extend(resource(14, 1, &group));
    all.extend(resource(16, 1, &version(&env::var("CARGO_PKG_VERSION").unwrap())));
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("about.res");
    fs::write(&out, all).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
