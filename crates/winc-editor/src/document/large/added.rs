//! 新增缓冲只追加；每隔约 4 KiB 记录字符和换行数，整篇替换后也能快速定位。

use super::{Piece, Source};

const STRIDE: usize = 4 << 10;

#[derive(Clone, Copy, Default)]
struct Position {
    byte: usize,
    char: u64,
    line: u64,
}

#[derive(Clone)]
pub(super) struct Added {
    pub(super) text: String,
    checkpoints: Vec<Position>,
    end: Position,
}

impl Default for Added {
    fn default() -> Self {
        Self {
            text: String::new(),
            checkpoints: vec![Position::default()],
            end: Position::default(),
        }
    }
}

impl Added {
    /// 快照撤销计入文本和稀疏索引的内存，保持撤销历史的回收预算准确。
    pub(super) fn capacity(&self) -> usize {
        self.text.capacity() + self.checkpoints.capacity() * std::mem::size_of::<Position>()
    }

    pub(super) fn append(&mut self, text: &str) -> Piece {
        let start = self.end;
        let mut rest = text;
        // 接着最后一个检查点累计距离，连续逐字输入也不会留下越来越长的无索引区间。
        let mut last = self.checkpoints.last().expect("至少有起点").byte;
        while !rest.is_empty() {
            let mut take = (STRIDE - (self.end.byte - last)).min(rest.len());
            while !rest.is_char_boundary(take) {
                take += 1;
            }
            let chunk = &rest[..take];
            self.end.byte += take;
            self.end.char += chunk.chars().count() as u64;
            self.end.line += memchr::memchr_iter(b'\n', chunk.as_bytes()).count() as u64;
            if self.end.byte - last >= STRIDE {
                self.checkpoints.push(self.end);
                last = self.end.byte;
            }
            rest = &rest[take..];
        }
        self.text.push_str(text);
        Piece {
            source: Source::Added,
            start: start.byte as u64,
            bytes: text.len() as u64,
            chars: self.end.char - start.char,
            newlines: self.end.line - start.line,
            source_char: start.char,
            source_line: start.line,
        }
    }

    pub(super) fn locate_char(&self, char: u64) -> (u64, u64) {
        let char = char.min(self.end.char);
        let i = self.checkpoints.partition_point(|p| p.char <= char) - 1;
        let at = self.checkpoints[i];
        let rest = &self.text[at.byte..];
        let take = rest
            .char_indices()
            .nth((char - at.char) as usize)
            .map_or(rest.len(), |(byte, _)| byte);
        let line = at.line + memchr::memchr_iter(b'\n', &rest.as_bytes()[..take]).count() as u64;
        ((at.byte + take) as u64, line)
    }

    pub(super) fn locate_line(&self, line: u64) -> (u64, u64) {
        let line = line.min(self.end.line);
        if line == 0 {
            return (0, 0);
        }
        // 检查点可能位于行内：取目标行之前的最后一个，避免越过目标行首。
        // 即使前一行很长，也会从它靠近行尾的检查点开始，最多扫描约 4 KiB。
        let i = self.checkpoints.partition_point(|p| p.line < line) - 1;
        let at = self.checkpoints[i];
        let rest = &self.text[at.byte..];
        let take = memchr::memchr_iter(b'\n', rest.as_bytes())
            .nth((line - at.line) as usize - 1)
            .expect("缓冲中有这么多换行")
            + 1;
        (
            (at.byte + take) as u64,
            at.char + rest[..take].chars().count() as u64,
        )
    }
}
