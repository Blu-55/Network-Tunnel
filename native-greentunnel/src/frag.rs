//! TLS ClientHello fragmentation (native port of GreenTunnel 3.0.5
//! `core/tls/fragment.js`).

pub const TLS_HEADER_SIZE: usize = 5;
const CONTENT_TYPE_HANDSHAKE: u8 = 0x16;
const HANDSHAKE_TYPE_CLIENT_HELLO: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentSettings {
    pub enabled: bool,
    pub size: usize,
    pub tls_records: bool,
    pub delay_ms: u64,
}

impl Default for FragmentSettings {
    fn default() -> Self {
        FragmentSettings {
            enabled: true,
            size: 40,
            tls_records: false,
            delay_ms: 0,
        }
    }
}

/// True when `data` starts with a TLS handshake record carrying a ClientHello.
pub fn is_client_hello(data: &[u8]) -> bool {
    data.len() > TLS_HEADER_SIZE
        && data[0] == CONTENT_TYPE_HANDSHAKE
        && data[TLS_HEADER_SIZE] == HANDSHAKE_TYPE_CLIENT_HELLO
}

/// Split a ClientHello so no single piece contains a complete SNI.
/// Returns `[data]` unchanged when fragmentation is off or the payload is not a
/// ClientHello (e.g. SSH over CONNECT or plain sockets pass through intact).
pub fn fragment_client_hello(data: &[u8], settings: FragmentSettings) -> Vec<Vec<u8>> {
    if !settings.enabled || settings.size < 1 || !is_client_hello(data) {
        return vec![data.to_vec()];
    }
    if settings.tls_records {
        split_into_records(data, settings.size)
    } else {
        split_bytes(data, settings.size)
    }
}

pub fn split_bytes(data: &[u8], size: usize) -> Vec<Vec<u8>> {
    data.chunks(size.max(1)).map(|c| c.to_vec()).collect()
}

/// Re-frame one TLS record's payload into N records of at most `size` bytes,
/// reusing the original content type and legacy version. Anything after the
/// first record is forwarded untouched as a final piece.
pub fn split_into_records(data: &[u8], size: usize) -> Vec<Vec<u8>> {
    if data.len() < TLS_HEADER_SIZE {
        return vec![data.to_vec()];
    }
    let content_type = data[0];
    let version_major = data[1];
    let version_minor = data[2];
    let declared = u16::from_be_bytes([data[3], data[4]]) as usize;
    let payload_end = (TLS_HEADER_SIZE + declared).min(data.len());
    let payload = &data[TLS_HEADER_SIZE..payload_end];
    let mut records = Vec::new();
    for slice in payload.chunks(size.max(1)) {
        let len = slice.len() as u16;
        let mut record = Vec::with_capacity(TLS_HEADER_SIZE + slice.len());
        record.push(content_type);
        record.push(version_major);
        record.push(version_minor);
        record.extend_from_slice(&len.to_be_bytes());
        record.extend_from_slice(slice);
        records.push(record);
    }
    let trailing = &data[payload_end..];
    if !trailing.is_empty() {
        records.push(trailing.to_vec());
    }
    if records.is_empty() {
        vec![data.to_vec()]
    } else {
        records
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hello(len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len];
        v[0] = 0x16;
        v[1] = 0x03;
        v[2] = 0x01;
        let payload_len = (len - TLS_HEADER_SIZE) as u16;
        v[3..5].copy_from_slice(&payload_len.to_be_bytes());
        v[5] = 0x01;
        v
    }

    #[test]
    fn detects_client_hello_only() {
        assert!(is_client_hello(&sample_hello(64)));
        let mut other = sample_hello(64);
        other[5] = 0x02;
        assert!(!is_client_hello(&other));
        assert!(!is_client_hello(b"GET / HTTP/1.1\r\n\r\n"));
        assert!(!is_client_hello(&[0x16, 0x03, 0x01, 0, 0]));
    }

    #[test]
    fn splits_tcp_bytes_and_reassembles_unchanged() {
        let hello = sample_hello(200);
        let pieces = fragment_client_hello(
            &hello,
            FragmentSettings {
                size: 40,
                ..Default::default()
            },
        );
        assert_eq!(pieces.len(), 5);
        assert!(pieces.iter().all(|p| p.len() <= 40));
        let joined: Vec<u8> = pieces.concat();
        assert_eq!(joined, hello);
    }

    #[test]
    fn tls_record_split_reframes_each_piece_with_header() {
        let hello = sample_hello(120);
        let pieces = split_into_records(&hello, 40);
        // payload 115 bytes -> 3 records of 40,40,35
        assert_eq!(pieces.len(), 3);
        for p in &pieces {
            assert_eq!(p[0], 0x16);
            assert_eq!(&p[1..3], &[0x03, 0x01]);
            assert_eq!(u16::from_be_bytes([p[3], p[4]]) as usize, p.len() - 5);
            assert!(p.len() <= 45);
        }
        // Handshake payload itself is preserved across records
        let payload: Vec<u8> = pieces.iter().flat_map(|p| p[5..].iter().copied()).collect();
        assert_eq!(payload, hello[5..].to_vec());
    }

    #[test]
    fn trailing_second_record_is_forwarded_untouched() {
        let mut data = sample_hello(20);
        // declared payload 15 bytes, then append a coalesced second record
        let trailing = vec![0x14, 0x03, 0x03, 0x00, 0x01, 0x01];
        data.extend_from_slice(&trailing);
        let pieces = split_into_records(&data, 10);
        assert_eq!(pieces.last().unwrap(), &trailing);
    }

    #[test]
    fn disabled_or_non_hello_is_forwarded_untouched() {
        let hello = sample_hello(200);
        let off = fragment_client_hello(
            &hello,
            FragmentSettings {
                enabled: false,
                ..Default::default()
            },
        );
        assert_eq!(off.len(), 1);
        let ssh = b"SSH-2.0-OpenSSH_9.0\r\n";
        let pieces = fragment_client_hello(ssh, FragmentSettings::default());
        assert_eq!(pieces, vec![ssh.to_vec()]);
    }
}
