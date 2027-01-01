use std::{
    io::{self, Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
};

#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
    phase: Mutex<String>,
    detail: Mutex<String>,
    console: bool,
}

pub struct Snapshot {
    pub phase: String,
    pub detail: String,
    pub done: u64,
    pub total: u64,
}

impl Progress {
    pub fn console() -> Self {
        Self {
            console: true,
            ..Self::default()
        }
    }

    pub fn start(&self, phase: &str, total: u64) {
        phase.clone_into(&mut self.phase.lock().unwrap());
        self.detail.lock().unwrap().clear();
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        if self.console {
            println!("{phase}…");
        }
    }

    pub fn detail(&self, detail: &str) {
        detail.clone_into(&mut self.detail.lock().unwrap());
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    pub fn check(&self) -> io::Result<()> {
        if self.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase.lock().unwrap().clone(),
            detail: self.detail.lock().unwrap().clone(),
            done: self.done.load(Relaxed),
            total: self.total.load(Relaxed),
        }
    }

    pub fn copy(&self, source: &mut dyn Read, target: &mut dyn Write) -> io::Result<u64> {
        let mut buffer = vec![0; 1 << 18];
        let mut copied = 0;
        loop {
            self.check()?;
            let count = source.read(&mut buffer)?;
            if count == 0 {
                return Ok(copied);
            }
            target.write_all(&buffer[..count])?;
            copied += count as u64;
            self.advance(count as u64);
        }
    }

    pub fn advance(&self, bytes: u64) {
        let before = self.done.fetch_add(bytes, Relaxed);
        let total = self.total.load(Relaxed).max(1);
        let tenth = |done: u64| done * 10 / total;
        if self.console && tenth(before) != tenth(before + bytes) {
            println!("  {} %", tenth(before + bytes) * 10);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_and_counts_until_cancelled() {
        let progress = Progress::default();
        progress.start("test", 5);
        let mut target = Vec::new();
        progress.copy(&mut &b"hello"[..], &mut target).unwrap();
        assert_eq!(target, b"hello");
        assert_eq!(progress.snapshot().done, 5);
        progress.cancel();
        assert!(progress.copy(&mut &b"x"[..], &mut target).is_err());
    }
}
