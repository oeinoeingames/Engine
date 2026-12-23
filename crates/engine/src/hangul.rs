//! Original 17×17 pixel lettering. Compose a syllable in a small stack bitmap
//! using the Unicode Hangul syllable order. No OS font or texture atlas needed.
const ONSET: [usize; 19] = [
    0, 1, 3, 6, 7, 8, 16, 17, 18, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29,
];
const CODA: [usize; 27] = [
    0, 1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 20, 21, 22, 23, 25, 26, 27, 28,
    29,
];
pub const SIDE: i32 = 17;
pub type Bitmap = [u32; SIDE as usize];

pub fn supported(ch: char) -> bool {
    matches!(ch,'가'..='힣'|'ㄱ'..='ㅣ')
}
struct Pen(Bitmap);
impl Pen {
    fn h(&mut self, l: usize, r: usize, y: usize) {
        self.0[y] |= ((1 << (r - l + 1)) - 1) << l;
    }
    fn v(&mut self, x: usize, t: usize, b: usize) {
        for row in &mut self.0[t..=b] {
            *row |= 1 << x;
        }
    }
    fn roof(&mut self, l: usize, t: usize, r: usize, b: usize) {
        let m = (l + r) / 2;
        for x in l..=r {
            let half = if x <= m { m - l } else { r - m };
            let y = t + ((b - t) * x.abs_diff(m) + half / 2) / half;
            self.0[y] |= 1 << x;
        }
        for (dy, row) in self.0[t..=b].iter_mut().enumerate() {
            let span = b - t;
            let a = m - ((m - l) * dy + span / 2) / span;
            let z = m + ((r - m) * dy + span / 2) / span;
            *row |= (1 << a) | (1 << z);
        }
    }
    fn ring(&mut self, l: usize, t: usize, r: usize, b: usize) {
        let inset = ((r - l).min(b - t) / 4).max(1);
        self.h(l + inset, r - inset, t);
        self.h(l + inset, r - inset, b);
        self.v(l, t + inset, b - inset);
        self.v(r, t + inset, b - inset);
        for i in 1..inset {
            let row = (1 << (l + i)) | (1 << (r - i));
            self.0[t + inset - i] |= row;
            self.0[b - inset + i] |= row;
        }
    }
    // Consonant indices follow compatibility jamo ㄱ through ㅎ.
    fn consonant(&mut self, index: usize, l: usize, t: usize, r: usize, b: usize) {
        let pair = match index {
            1 => Some((0, 0)),
            2 => Some((0, 20)),
            4 => Some((3, 23)),
            5 => Some((3, 29)),
            7 => Some((6, 6)),
            9 => Some((8, 0)),
            10 => Some((8, 16)),
            11 => Some((8, 17)),
            12 => Some((8, 20)),
            13 => Some((8, 27)),
            14 => Some((8, 28)),
            15 => Some((8, 29)),
            18 => Some((17, 17)),
            19 => Some((17, 20)),
            21 => Some((20, 20)),
            24 => Some((23, 23)),
            _ => None,
        };
        if let Some((left, right)) = pair {
            let m = (l + r) / 2;
            self.consonant(left, l, t, m - 1, b);
            self.consonant(right, m + 1, t, r, b);
            return;
        }
        let y = (t + b) / 2;
        match index {
            0 | 26 => {
                self.h(l, r, t);
                self.v(r, t, b);
                if index == 26 {
                    self.h(l, r, y)
                }
            }
            3 | 6 | 16 | 27 => {
                self.v(l, t, b);
                self.h(l, r, b);
                if index != 3 {
                    self.h(l, r, t)
                }
                if index == 16 {
                    self.v(r, t, b)
                }
                if index == 27 {
                    self.h(l, r, y)
                }
            }
            8 => {
                self.h(l, r, t);
                self.v(r, t, y);
                self.h(l, r, y);
                self.v(l, y, b);
                self.h(l, r, b);
            }
            17 => {
                self.v(l, t, b);
                self.v(r, t, b);
                self.h(l, r, y);
                self.h(l, r, b);
            }
            20 => self.roof(l, t, r, b),
            22 => self.ring(l, t, r, b),
            23 | 25 => {
                let bar = if index == 25 {
                    self.h(l + 1, r - 1, t);
                    t + 2
                } else {
                    t
                };
                self.h(l, r, bar);
                self.roof(l, bar + 1, r, b);
            }
            28 => {
                self.h(l, r, t);
                self.h(l, r, b);
                let d = ((r - l) / 4).max(1);
                self.v(l + d, t, b);
                self.v(r - d, t, b);
            }
            29 => {
                let bar = t + ((b - t) / 4).max(1);
                self.h(l + 1, r - 1, t);
                self.h(l, r, bar);
                self.ring(l, bar + 1, r, b);
            }
            _ => unreachable!(),
        }
    }
    fn vertical(&mut self, v: usize, l: usize, t: usize, r: usize, b: usize) {
        if v == 20 {
            self.v((l + r) / 2, t, b);
            return;
        }
        let second = v % 2 == 1;
        let right = if second {
            self.v(r, t, b);
            r - 2
        } else {
            r
        };
        let y = (t + b) / 2;
        if v < 4 {
            self.v(l, t, b)
        } else {
            self.v(right, t, b)
        }
        if matches!(v, 2 | 3 | 6 | 7) {
            self.h(l, right, y - 2);
            self.h(l, right, y + 2);
        } else {
            self.h(l, right, y);
        }
    }
    fn horizontal(&mut self, v: usize, l: usize, t: usize, r: usize, b: usize) {
        let x = (l + r) / 2;
        self.h(
            l,
            r,
            match v {
                8 | 12 => b,
                13 | 17 => t,
                _ => (t + b) / 2,
            },
        );
        match v {
            8 | 13 => self.v(x, t, b),
            12 | 17 => {
                self.v(x - 2, t, b);
                self.v(x + 2, t, b);
            }
            _ => {}
        }
    }
}

pub fn rows(ch: char) -> Bitmap {
    let mut pen = Pen([0; 17]);
    if ('ㄱ'..='ㅣ').contains(&ch) {
        let i = ch as usize - 'ㄱ' as usize;
        match i {
            0..=29 => pen.consonant(i, 2, 2, 14, 14),
            38 | 42 | 43 | 47 | 48 => pen.horizontal(i - 30, 1, 6, 15, 10),
            30..=37 | 50 => pen.vertical(i - 30, 5, 1, 11, 15),
            _ => compound(&mut pen, i - 30, 16, None),
        }
        return pen.0;
    }
    let code = ch as usize - '가' as usize;
    let (initial, v, coda) = (ONSET[code / 588], code / 28 % 21, code % 28);
    let bottom = if coda != 0 { 10 } else { 16 };
    match v {
        0..=7 | 20 => {
            let edge = if v == 20 { 11 } else { 9 };
            pen.consonant(initial, 0, 1, edge, bottom - 1);
            pen.vertical(v, edge + 2, 0, 16, bottom);
        }
        8 | 12 | 13 | 17 | 18 => {
            pen.consonant(initial, 2, 0, 14, bottom - 4);
            pen.horizontal(v, 0, bottom - 2, 16, bottom);
        }
        _ => compound(&mut pen, v, bottom, Some(initial)),
    }
    if coda != 0 {
        pen.consonant(CODA[coda - 1], 2, 12, 14, 16)
    }
    pen.0
}
fn compound(pen: &mut Pen, v: usize, bottom: usize, initial: Option<usize>) {
    let (h, v) = match v {
        9 => (8, 0),
        10 => (8, 1),
        11 => (8, 20),
        14 => (13, 4),
        15 => (13, 5),
        16 => (13, 20),
        19 => (18, 20),
        _ => unreachable!(),
    };
    if let Some(index) = initial {
        pen.consonant(index, 0, 0, 9, bottom - 4);
    }
    pen.horizontal(h, 0, bottom - 2, 10, bottom);
    pen.vertical(v, 12, 0, 16, bottom);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modern_syllables_have_distinct_bounded_shapes() {
        let mut seen = alloc::collections::BTreeMap::new();
        for ch in '가'..='힣' {
            let mask = rows(ch);
            assert!(mask.iter().any(|r| *r != 0));
            assert!(mask.iter().all(|r| *r < 1 << 17));
            assert_eq!(seen.insert(mask, ch), None, "duplicate shape for {ch}");
        }
        for ch in 'ㄱ'..='ㅣ' {
            assert!(rows(ch).iter().any(|r| *r != 0));
        }
    }
}
