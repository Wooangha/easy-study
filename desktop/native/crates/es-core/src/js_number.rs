//! JavaScript's Number.prototype.toString (radix 10, also what JSON.stringify and template strings write) and
//! Number.prototype.toFixed, for numbers the web client shows or sends as text ("1.25×", "4.3 GB", a request body).
//! Checked against V8's own answers (tests/golden/recording.json).

/// The shortest digits that read back as `x` (> 0, finite) and the decimal exponent `n` of JavaScript's
/// Number::toString: x = 0.d1d2…dk × 10^n.
fn shortest_digits(x: f64) -> (String, i32) {
    // `{:e}` writes the shortest round-trip digits as "d.ddde±x".
    let s = format!("{x:e}");
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    (digits.to_string(), exp.parse::<i32>().unwrap_or(0) + 1)
}

/// String(x): "1.25", "1", "0.000001", "1e-7", "1e+21", "-3.5", "NaN", "Infinity"; -0 is "0".
pub fn js_number_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0. {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0. { "Infinity".into() } else { "-Infinity".into() };
    }
    let sign = if x < 0. { "-" } else { "" };
    let (digits, n) = shortest_digits(x.abs());
    let k = digits.len() as i32;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e = if e < 0 { format!("-{}", -e) } else { format!("+{e}") };
        if k == 1 { format!("{digits}e{e}") } else { format!("{}.{}e{e}", &digits[..1], &digits[1..]) }
    };
    format!("{sign}{body}")
}

/// x.toFixed(digits) (digits 0..=100): the exact binary value rounded to `digits` decimals, a tie away from zero
/// (V8: "the larger n" of the magnitude), so 0.25 → "0.3" where Rust's `{:.1}` writes "0.2". |x| ≥ 1e21 is String(x).
pub fn js_to_fixed(x: f64, digits: usize) -> String {
    if !x.is_finite() || x.abs() >= 1e21 {
        return js_number_string(x);
    }
    let negative = x < 0.;
    // Every double below 1e21 has an exact decimal expansion within 1074 fractional digits.
    let exact = format!("{:.1100}", x.abs());
    let (int, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut kept: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).map(|b| b - b'0').collect();
    if frac.as_bytes().get(digits).is_some_and(|&d| d >= b'5') {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, 1);
                break;
            }
            i -= 1;
            if kept[i] == 9 {
                kept[i] = 0;
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let text: String = kept.iter().map(|d| char::from(b'0' + d)).collect();
    let split = text.len() - digits;
    let (int, frac) = text.split_at(split);
    let int = int.trim_start_matches('0');
    let int = if int.is_empty() { "0" } else { int };
    let body = if digits == 0 { int.to_string() } else { format!("{int}.{frac}") };
    // V8 keeps the sign of a negative number that rounds to zero ("-0.0"), not of -0 itself.
    if negative { format!("-{body}") } else { body }
}
