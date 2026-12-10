//! JavaScript's Date.parse and Date.prototype.toISOString for the timestamps the server writes (`toISOString()`), so a
//! time compares and adds up as in the web client: milliseconds since 1970 as an f64, NaN for a string that is not a
//! time. Checked against V8's own answers (tests/golden/chat.json).

/// The largest distance from 1970 a Date holds (±100,000,000 days).
pub const MAX_TIME_MS: f64 = 8.64e15;
const DAY_MS: i64 = 86_400_000;

struct Cursor<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        let hit = self.peek().is_some_and(|x| x.eq_ignore_ascii_case(&c));
        if hit {
            self.i += 1;
        }
        hit
    }

    /// Exactly `n` ASCII digits.
    fn digits(&mut self, n: usize) -> Option<i64> {
        let run = self.b.get(self.i..self.i + n)?;
        if !run.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.i += n;
        Some(run.iter().fold(0, |v, d| v * 10 + i64::from(d - b'0')))
    }
}

/// Days from 1970-01-01 to the given day of the proleptic Gregorian calendar (month 1-12, day 1-31).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year, month (1-12) and day (1-31) of a day counted from 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Date.parse as V8 reads an ISO 8601 timestamp: `YYYY`, `YYYY-MM` or `YYYY-MM-DD` (UTC, a trailing `Z` allowed), or
/// such a date and `THH:mm`, `THH:mm:ss` or `THH:mm:ss.s…` (any number of fraction digits, cut to the millisecond) with
/// `Z`, `±HH:mm` or `±HHmm`; `T` and `Z` in either case; years also as `±YYYYYY` (not `-000000`). Days 29-31 of a
/// shorter month run into the next one, 24:00 is the end of the day. NaN for anything else, and beyond ±MAX_TIME_MS.
/// Not like V8: a time without `Z` or an offset is read as UTC (V8: local time), and V8's legacy forms
/// ('2026-09-29 03:00:00Z', '2026-9-29') are NaN here; the server writes neither.
pub fn date_parse(s: &str) -> f64 {
    parse(s).unwrap_or(f64::NAN)
}

fn parse(s: &str) -> Option<f64> {
    let mut c = Cursor { b: s.as_bytes(), i: 0 };
    let year = match c.peek()? {
        sign @ (b'+' | b'-') => {
            c.i += 1;
            let y = c.digits(6)?;
            if sign == b'-' {
                if y == 0 {
                    return None;
                }
                -y
            } else {
                y
            }
        }
        _ => c.digits(4)?,
    };
    let (mut month, mut day) = (1, 1);
    if c.eat(b'-') {
        month = c.digits(2)?;
        if c.eat(b'-') {
            day = c.digits(2)?;
        }
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (mut time_ms, mut offset_min) = (0, 0);
    if c.eat(b'T') {
        let hours = c.digits(2)?;
        if !c.eat(b':') {
            return None;
        }
        let minutes = c.digits(2)?;
        let (mut seconds, mut millis) = (0, 0);
        if c.eat(b':') {
            seconds = c.digits(2)?;
            if c.eat(b'.') {
                let start = c.i;
                while c.peek().is_some_and(|d| d.is_ascii_digit()) {
                    if c.i - start < 3 {
                        millis = millis * 10 + i64::from(c.b[c.i] - b'0');
                    }
                    c.i += 1;
                }
                match c.i - start {
                    0 => return None,
                    1 => millis *= 100,
                    2 => millis *= 10,
                    _ => {}
                }
            }
        }
        if hours > 24 || minutes > 59 || seconds > 59 || (hours == 24 && (minutes, seconds, millis) != (0, 0, 0)) {
            return None;
        }
        time_ms = ((hours * 60 + minutes) * 60 + seconds) * 1000 + millis;
        if !c.eat(b'Z')
            && let Some(sign @ (b'+' | b'-')) = c.peek()
        {
            c.i += 1;
            let h = c.digits(2)?;
            c.eat(b':');
            let m = c.digits(2)?;
            if h > 23 || m > 59 {
                return None;
            }
            offset_min = if sign == b'-' { -(h * 60 + m) } else { h * 60 + m };
        }
    } else {
        c.eat(b'Z');
    }
    if c.i != c.b.len() {
        return None;
    }
    let t = (days_from_civil(year, month, 1) + day - 1) * DAY_MS + time_ms - offset_min * 60_000;
    let t = t as f64;
    (t.abs() <= MAX_TIME_MS).then_some(t)
}

/// Date.prototype.toISOString of a time (cut towards zero to the millisecond, as a Date holds it):
/// "2026-09-29T03:00:00.000Z", years before 0 or after 9999 as "-000001" / "+010000". None where JavaScript throws (NaN,
/// beyond ±MAX_TIME_MS).
pub fn iso_string(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms.abs() > MAX_TIME_MS {
        return None;
    }
    let t = ms.trunc() as i64;
    let (year, month, day) = civil_from_days(t.div_euclid(DAY_MS));
    let rem = t.rem_euclid(DAY_MS);
    let (h, m, s, millis) = (rem / 3_600_000, rem / 60_000 % 60, rem / 1000 % 60, rem % 1000);
    let year = match year {
        0..=9999 => format!("{year:04}"),
        y if y < 0 => format!("-{:06}", -y),
        y => format!("+{y:06}"),
    };
    Some(format!("{year}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{millis:03}Z"))
}
