use std::collections::VecDeque;

/// Tampon circulaire borné, indexé par un curseur absolu (octets depuis l'ouverture).
pub struct Ring {
    buf: VecDeque<u8>,
    pub start: u64,
    capacity: usize,
}
impl Ring {
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(capacity.min(1 << 20)),
            start: 0,
            capacity: capacity.max(1024),
        }
    }
    pub fn end(&self) -> u64 {
        self.start + self.buf.len() as u64
    }
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend(data.iter().copied());
        while self.buf.len() > self.capacity {
            self.buf.pop_front();
            self.start += 1;
        }
    }
    /// Renvoie (texte, next_cursor, has_more, truncated).
    /// truncated = le curseur demandé a été évincé. Respecte les UTF-8 fractionnés :
    /// un caractère incomplet en fin de fenêtre est retenu pour le prochain appel.
    pub fn read(&self, cursor: u64, max_bytes: usize) -> (String, u64, bool, bool) {
        let end = self.end();
        if cursor >= end {
            return (String::new(), end, false, cursor > end);
        }
        let truncated = cursor < self.start;
        let from = if truncated { self.start } else { cursor };
        let avail = (end - from) as usize;
        let want = avail.min(max_bytes.max(1));
        let skip = (from - self.start) as usize;
        let raw: Vec<u8> = self.buf.iter().skip(skip).take(want).copied().collect();
        let valid = valid_utf8_prefix(&raw);
        let text = String::from_utf8_lossy(&raw[..valid]).into_owned();
        let next = from + valid as u64;
        (text, next, next < end, truncated)
    }
}

pub fn valid_utf8_prefix(b: &[u8]) -> usize {
    match std::str::from_utf8(b) {
        Ok(_) => b.len(),
        Err(e) => {
            let up = e.valid_up_to();
            if e.error_len().is_none() {
                up
            } else {
                b.len()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn eviction_signals_truncation() {
        let mut r = Ring::new(1024);
        r.push(&vec![b'a'; 2000]);
        let (_t, _n, _m, tr) = r.read(0, 100);
        assert!(tr);
        assert_eq!(r.end(), 2000);
    }
    #[test]
    fn split_utf8_is_held_back() {
        let mut r = Ring::new(4096);
        r.push("héllo".as_bytes());
        let (t, next, _, _) = r.read(0, 2); // coupe au milieu de 'é' (2 octets)
        assert_eq!(t, "h");
        assert_eq!(next, 1);
        let (t2, _, _, _) = r.read(next, 100);
        assert_eq!(t2, "éllo");
    }
}
