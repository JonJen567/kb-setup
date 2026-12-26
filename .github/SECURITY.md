# Security policy

## Which versions

Only the [newest version](https://github.com/JonJen567/kb-setup/releases/latest) gets repairs. KB.Setup shows when there is a new one and installs it with one button.

## Tell us about a hole

**Please do not open a public issue.** Open the [Security tab](https://github.com/JonJen567/kb-setup/security) and choose **Report a vulnerability**. Only those who look after the project can read it.

Write what someone could do with it, the steps that show it, and the versions of KB.Setup and Windows. Leave out your own keys, addresses and `config.json`.

KB.Setup is made in spare time, so an answer can take some days. We tell you whether we see the same, and when it is repaired. Please wait with telling others until the new version is out. You are named in its notes if you want to be. There is no reward in money.

## What counts

For example, when

- another website, another PC or another person on this PC can steer KB.Setup or read from it. Its server answers only this PC, at `127.0.0.1`
- an update or a device file is accepted without the right signature, or is shown as checked when it is not
- keys for lamps, Spotify or Home Assistant end up in a log, in the text under "Something is wrong", in a saved copy or on the network where they do not belong
- a name, a file or an answer from a device makes KB.Setup run something
- what runs as administrator can be changed by a program that is not
- Storage deletes something that nobody chose

A program that already runs as you can read your files, `config.json` among them. That alone is not a hole in KB.Setup.

Holes in OpenRGB, USBPcap or Home Assistant belong with those projects.
