//! MD5 (RFC 1321), used only to verify portage's md5 caches.

fn block(state: &mut [u32; 4], chunk: &[u8]) {
    const SHIFT: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let m: Vec<u32> = chunk.as_chunks().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64 {
        let (f, g) = match i / 16 {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let k = (((i + 1) as f64).sin().abs() * 4294967296.0) as u32;
        let f = f.wrapping_add(a).wrapping_add(k).wrapping_add(m[g]);
        (a, d, c) = (d, c, b);
        b = b.wrapping_add(f.rotate_left(SHIFT[i / 16][i % 4]));
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d]) {
        *s = s.wrapping_add(v);
    }
}

pub fn md5_hex(data: &[u8]) -> String {
    let mut state = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let (chunks, rest) = data.as_chunks::<64>();
    chunks.iter().for_each(|c| block(&mut state, c));
    let mut rest = rest.to_vec();
    rest.push(0x80);
    while rest.len() % 64 != 56 {
        rest.push(0);
    }
    rest.extend((data.len() as u64 * 8).to_le_bytes());
    rest.as_chunks::<64>().0.iter().for_each(|c| block(&mut state, c));
    state.iter().flat_map(|s| s.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

pub fn verify_md5sum(file: &str, md5sum: &str) -> bool {
    std::fs::read(file).is_ok_and(|d| md5_hex(&d).eq_ignore_ascii_case(md5sum))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc1321() {
        assert_eq!(super::md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            super::md5_hex(&b"1234567890".repeat(8)),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }
}
