use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::Instant,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

#[derive(Clone)]
pub struct Row {
    id: u64,
    pub time: String,
    pub endpoint: String,
    pub model: String,
    pub mode: &'static str,
    pub status: String,
    pub code: u16,
    start: Instant,
    pub duration: Option<u128>,
    pub first: Option<u128>,
    pub output: Option<u64>,
    pub total: Option<u64>,
}
impl Row {
    pub fn elapsed(&self) -> String {
        let ms = self
            .duration
            .unwrap_or_else(|| self.start.elapsed().as_millis());
        if ms >= 1000 {
            format!("{:.2} s", ms as f64 / 1000.)
        } else {
            format!("{ms} ms")
        }
    }
    pub fn tokens(&self) -> String {
        self.total.map_or("—".into(), |n| format!("{n} tok"))
    }
    pub fn line(&self) -> String {
        format!(
            "{}  {}  {}  {}  {}  {}  {}  首字 {} ms",
            self.time,
            self.endpoint,
            self.model,
            self.mode,
            self.status,
            self.elapsed(),
            self.tokens(),
            self.first.map_or("—".to_owned(), |n| n.to_string())
        )
    }
}
#[derive(Default)]
pub struct Journal(Mutex<VecDeque<Row>>);
pub static LOG: LazyLock<Arc<Journal>> = LazyLock::new(Arc::default);
impl Journal {
    pub fn snapshot(&self) -> Vec<Row> {
        self.0.lock().unwrap().iter().cloned().collect()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear()
    }
    pub fn begin(self: &Arc<Self>, endpoint: &str) -> Arc<Trace> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let mut t = unsafe { std::mem::zeroed() };
        unsafe { GetLocalTime(&mut t) };
        let time = format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond);
        let mut entries = self.0.lock().unwrap();
        entries.push_front(Row {
            id,
            time,
            endpoint: endpoint.into(),
            model: "—".into(),
            mode: "本地",
            status: "处理中".into(),
            code: 0,
            start: Instant::now(),
            duration: None,
            first: None,
            output: None,
            total: None,
        });
        entries.truncate(200);
        Arc::new(Trace {
            id,
            log: self.clone(),
        })
    }
}
pub struct Trace {
    id: u64,
    log: Arc<Journal>,
}
impl Trace {
    fn edit(&self, f: impl FnOnce(&mut Row)) {
        if let Some(row) = self
            .log
            .0
            .lock()
            .unwrap()
            .iter_mut()
            .find(|r| r.id == self.id && r.duration.is_none())
        {
            f(row)
        }
    }
    pub fn model(&self, s: &str) {
        if !s.is_empty()
            && s.len() <= 80
            && !s.to_ascii_lowercase().contains("sk-")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
        {
            self.edit(|r| r.model = s.into())
        }
    }
    pub fn mode(&self, s: &'static str) {
        self.edit(|r| r.mode = s)
    }
    pub fn first(&self) {
        self.edit(|r| r.first = Some(r.start.elapsed().as_millis()))
    }
    pub fn usage(&self, u: &serde_json::Value) {
        self.edit(|r| {
            r.output = u["output_tokens"].as_u64();
            r.total = u["total_tokens"].as_u64();
        })
    }
    pub fn finish(&self, status: u16, detail: &str) {
        self.edit(|r| {
            r.code = status;
            r.status = if detail.is_empty() {
                format!("HTTP {status}")
            } else {
                format!("{status} {detail}")
            };
            r.duration = Some(r.start.elapsed().as_millis());
        })
    }
}
impl Drop for Trace {
    fn drop(&mut self) {
        self.finish(499, "已中断")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn performance_uses_successes_only() {
        let log = Arc::new(Journal::default());
        let t = log.begin("responses");
        t.edit(|r| {
            r.first = Some(200);
            r.duration = Some(2000);
            r.code = 200;
            r.output = Some(50);
        });
        log.begin("responses").finish(429, "");
        let other = log.begin("models");
        other.edit(|r| {
            r.duration = Some(2000);
            r.code = 200;
        });
        let p = crate::performance::Summary::from_rows(&log.snapshot());
        assert_eq!(p.avg, "2.00 s");
        assert_eq!(p.speed, "25.0");
        assert_eq!(p.first, "200 ms");
        assert_eq!(
            p.series,
            [
                vec![Some(2000.), Some(2000.)],
                vec![Some(200.), None],
                vec![Some(25.), None]
            ]
        )
    }
    #[test]
    fn bounded_private_log() {
        let j = Arc::new(Journal::default());
        for _ in 0..205 {
            j.begin("models").finish(200, "")
        }
        let t = j.begin("responses");
        t.model("sk-test");
        assert_eq!(j.snapshot().len(), 200);
        assert!(!j.snapshot()[0].line().contains("sk-test"));
        drop(t);
        assert_eq!(j.snapshot()[0].code, 499);
        let t = j.begin("responses");
        j.clear();
        t.finish(200, "");
        assert!(j.snapshot().is_empty())
    }
}
