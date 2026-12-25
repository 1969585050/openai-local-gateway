use crate::journal::Row;

#[derive(Default)]
pub struct Summary {
    pub series: [Vec<Option<f64>>; 3],
    pub avg: String,
    pub first: String,
    pub speed: String,
}
impl Summary {
    pub fn from_rows(rows: &[Row]) -> Self {
        let mut sum = 0;
        let mut count = 0;
        let mut first = 0;
        let mut n = 0;
        let mut tokens = 0u128;
        let mut time = 0;
        let mut data = Self::default();
        for row in rows.iter().filter(|r| r.duration.is_some()).take(24) {
            let ms = row.duration.unwrap();
            let ok = (200..300).contains(&row.code);

            if ok {
                data.series[0].push(Some(ms as f64));
                data.series[1].push(row.first.map(|v| v as f64));
                data.series[2].push(
                    row.output
                        .filter(|_| ms > 0)
                        .map(|t| t as f64 * 1000. / ms as f64),
                );
                sum += ms;
                count += 1;
                if let Some(v) = row.first {
                    first += v;
                    n += 1;
                }
                if let Some(t) = row.output.filter(|_| ms > 0) {
                    tokens += t as u128;
                    time += ms;
                }
            }
        }
        for series in &mut data.series {
            series.reverse();
        }
        let latency = |sum: u128, count: u128| {
            if count == 0 {
                "—".into()
            } else if sum / count >= 1000 {
                format!("{:.2} s", sum as f64 / count as f64 / 1000.)
            } else {
                format!("{} ms", sum / count)
            }
        };
        data.avg = latency(sum, count);
        data.first = latency(first, n);
        data.speed = if time > 0 {
            format!("{:.1}", tokens as f64 * 1000. / time as f64)
        } else {
            "—".into()
        };
        data
    }
}
