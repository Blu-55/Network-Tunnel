# Third-party notices

`dist/NetworkTunnel/THIRD-PARTY-NOTICES.txt` preserves the original project's
notice verbatim, including its historical Electron and npm entries. Those
entries describe 2.0.1. The Rust builds do not ship those runtimes.

The tool bundle contains the unchanged ByeDPI 0.17.3 and GoodbyeDPI 0.2.2
license files and the WinDivert, getline, and uthash notices distributed
with GoodbyeDPI. They are also available after extraction under
`%LOCALAPPDATA%\NetworkTunnel\runtime\<version>-<hash>`.

`native-greentunnel` implements the behavior of GreenTunnel 3.0.5
([upstream MIT project](https://github.com/SadeghHayeri/GreenTunnel)).
Rust dependency versions are recorded in `Cargo.lock`; their upstream
packages contain their respective license texts. No new license for the
Network Tunnel application is asserted here.
