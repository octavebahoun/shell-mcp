/// Émulateur de terminal minimal côté Rust : grille, curseur, écran alternatif.
/// SGR ignoré ; CSI curseur/effacement, OSC et charset gérés par suppression.
#[derive(Clone)]
pub struct Term {
    pub rows: usize,
    pub cols: usize,
    grid: Vec<Vec<char>>,
    alt: Vec<Vec<char>>,
    alt_active: bool,
    pub cx: usize,
    pub cy: usize,
    saved: (usize, usize),
    state: u8, // 0 normal, 1 esc, 2 csi, 3 osc, 4 osc_esc
    csi: String,
}
fn blank(rows: usize, cols: usize) -> Vec<Vec<char>> {
    vec![vec![' '; cols]; rows]
}
impl Term {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            grid: blank(rows, cols),
            alt: blank(rows, cols),
            alt_active: false,
            cx: 0,
            cy: 0,
            saved: (0, 0),
            state: 0,
            csi: String::new(),
        }
    }
    pub fn resize(&mut self, rows: usize, cols: usize) {
        for g in [&mut self.grid, &mut self.alt] {
            g.resize_with(rows, || vec![' '; cols]);
            for r in g.iter_mut() {
                r.resize(cols, ' ');
            }
        }
        self.rows = rows;
        self.cols = cols;
        self.cx = self.cx.min(cols.saturating_sub(1));
        self.cy = self.cy.min(rows.saturating_sub(1));
    }
    fn cur(&mut self) -> &mut Vec<Vec<char>> {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.grid
        }
    }
    pub fn screen_text(&self) -> String {
        let g = if self.alt_active {
            &self.alt
        } else {
            &self.grid
        };
        g.iter()
            .map(|r| r.iter().collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn mode(&self) -> &'static str {
        if self.alt_active {
            "alternate"
        } else {
            "normal"
        }
    }
    fn newline(&mut self) {
        if self.cy + 1 >= self.rows {
            let c = self.cols;
            let g = self.cur();
            g.remove(0);
            g.push(vec![' '; c]);
        } else {
            self.cy += 1;
        }
    }
    fn put(&mut self, ch: char) {
        if self.cx >= self.cols {
            self.cx = 0;
            self.newline();
        }
        let (x, y) = (self.cx, self.cy);
        self.cur()[y][x] = ch;
        self.cx += 1;
    }
    pub fn feed(&mut self, text: &str) {
        for ch in text.chars() {
            self.feed_char(ch);
        }
    }
    fn feed_char(&mut self, ch: char) {
        match self.state {
            1 => {
                // ESC
                self.state = match ch {
                    '[' => 2,
                    ']' => 3,
                    'P' | 'X' | '^' | '_' => 3,
                    '7' => {
                        self.saved = (self.cx, self.cy);
                        0
                    }
                    '8' => {
                        let s = self.saved;
                        self.cx = s.0;
                        self.cy = s.1;
                        0
                    }
                    '=' | '>' | '(' | ')' | '*' | '+' | '#' => 0,
                    _ => 0,
                };
                if self.state == 2 {
                    self.csi.clear();
                }
            }
            2 => {
                if ('\x40'..='\x7e').contains(&ch) {
                    self.csi_cmd(ch);
                    self.state = 0;
                } else {
                    self.csi.push(ch);
                }
            }
            3 => {
                // OSC / DCS : jusqu'à BEL ou ST
                if ch == '\x07' {
                    self.state = 0;
                } else if ch == '\x1b' {
                    self.state = 4;
                }
            }
            4 => {
                self.state = 0;
            }
            _ => match ch {
                '\x1b' => self.state = 1,
                '\n' => {
                    self.newline();
                }
                '\r' => self.cx = 0,
                '\x08' => self.cx = self.cx.saturating_sub(1),
                '\t' => self.cx = ((self.cx / 8) + 1) * 8,
                '\x07' | '\x00' => {}
                c if c < '\x20' => {}
                c => self.put(c),
            },
        }
    }
    fn csi_cmd(&mut self, fin: char) {
        let body = self.csi.trim_start_matches('?');
        let private = self.csi.starts_with('?');
        let nums: Vec<usize> = body.split(';').map(|s| s.parse().unwrap_or(0)).collect();
        let n = |i: usize| nums.get(i).copied().unwrap_or(0);
        match fin {
            'H' | 'f' => {
                self.cy = n(0).saturating_sub(1).min(self.rows - 1);
                self.cx = n(1).saturating_sub(1).min(self.cols - 1);
            }
            'A' => self.cy = self.cy.saturating_sub(n(0).max(1)),
            'B' => self.cy = (self.cy + n(0).max(1)).min(self.rows - 1),
            'C' => self.cx = (self.cx + n(0).max(1)).min(self.cols - 1),
            'D' => self.cx = self.cx.saturating_sub(n(0).max(1)),
            'G' => self.cx = n(0).saturating_sub(1).min(self.cols - 1),
            'd' => self.cy = n(0).saturating_sub(1).min(self.rows - 1),
            'J' => {
                let (rows, cols, cy, cx) = (self.rows, self.cols, self.cy, self.cx);
                let g = self.cur();
                match n(0) {
                    2 | 3 => *g = blank(rows, cols),
                    1 => {
                        for (y, row) in g.iter_mut().enumerate().take(cy + 1) {
                            for (x, cell) in row.iter_mut().enumerate() {
                                if y < cy || x <= cx {
                                    *cell = ' ';
                                }
                            }
                        }
                    }
                    _ => {
                        for (y, row) in g.iter_mut().enumerate().skip(cy) {
                            for (x, cell) in row.iter_mut().enumerate() {
                                if y > cy || x >= cx {
                                    *cell = ' ';
                                }
                            }
                        }
                    }
                }
                if n(0) >= 2 {
                    self.cx = 0;
                    self.cy = 0;
                }
            }
            'K' => {
                let (cy, cx) = (self.cy, self.cx);
                let g = self.cur();
                let row = &mut g[cy];
                match n(0) {
                    2 => row.iter_mut().for_each(|c| *c = ' '),
                    1 => row.iter_mut().take(cx + 1).for_each(|c| *c = ' '),
                    _ => row.iter_mut().skip(cx).for_each(|c| *c = ' '),
                }
            }
            'h' if private && (n(0) == 1049 || n(0) == 47 || n(0) == 1047) => {
                self.alt_active = true
            }
            'l' if private && (n(0) == 1049 || n(0) == 47 || n(0) == 1047) => {
                self.alt_active = false
            }
            's' => self.saved = (self.cx, self.cy),
            'u' => {
                let s = self.saved;
                self.cx = s.0;
                self.cy = s.1;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alt_screen_and_cursor() {
        let mut t = Term::new(4, 10);
        t.feed("hi\r\n\x1b[?1049hVIM\x1b[3;1Hbas");
        assert_eq!(t.mode(), "alternate");
        assert!(t.screen_text().contains("VIM"));
        t.feed("\x1b[?1049l");
        assert_eq!(t.mode(), "normal");
        assert!(t.screen_text().contains("hi"));
    }
}
