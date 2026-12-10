//! LLM Markdown before rendering: the port gives web/src/lib/mathDelimiters.ts's own answers (tests/golden/markdown.json,
//! written by scripts/native-golden.ts over pieces of 정리본 and chat Markdown and every pair of them).

use es_core::markdown::normalize_math_delimiters;

const GOLDEN: &str = include_str!("golden/markdown.json");

#[test]
fn math_delimiters_as_the_web_client_writes_them() {
    let cases: Vec<(String, String)> = serde_json::from_str(GOLDEN).unwrap();
    assert!(cases.len() > 1000);
    let wrong: Vec<_> = cases.iter().filter(|(input, want)| normalize_math_delimiters(input) != *want).collect();
    for (input, want) in wrong.iter().take(5) {
        eprintln!("input: {input:?}\n want: {want:?}\n  got: {:?}\n", normalize_math_delimiters(input));
    }
    assert!(wrong.is_empty(), "{} of {} differ", wrong.len(), cases.len());
}

#[test]
fn what_the_web_tests_check() {
    let md = "인라인 `$\\{ \\$ \\}$` 코드\n\n```\n$\\{ \\$ \\}$ \\( x \\)\n```";
    assert_eq!(normalize_math_delimiters(md), md, "code spans and fences are untouched");
    for partial in ["FOLLOW = $\\{ \\$ ", "a $x$ and \\( y", "price: $"] {
        assert_eq!(normalize_math_delimiters(partial), partial, "half-written");
    }
    assert_eq!(normalize_math_delimiters("$\\texttt{\\$}$"), "$\\texttt{{\\char36}}$");
    assert_eq!(normalize_math_delimiters("가격은 $5이고 할인하면 $3이에요. $x$"), "가격은 \\$5이고 할인하면 \\$3이에요. $x$");
}
