//! The version of a library arrangement (shared/layoutRevision.ts), for PutLayoutRequest.baseRevision: the server
//! refuses (409) a PUT computed from another arrangement than the current one. Computed by the server and the clients
//! alike from the top-level order and what every group holds (titles are left out).

use std::collections::{HashMap, HashSet};

use crate::types::{LayoutItem, LibraryLayout};

/// cyrb53 over the UTF-16 code units of `text`, as the TypeScript's `charCodeAt` / `Math.imul` compute it.
fn hash53(text: &str) -> String {
    let mut h1: u32 = 0xdead_beef;
    let mut h2: u32 = 0x41c6_ce57;
    for ch in text.encode_utf16() {
        let ch = u32::from(ch);
        h1 = (h1 ^ ch).wrapping_mul(2_654_435_761);
        h2 = (h2 ^ ch).wrapping_mul(1_597_334_677);
    }
    h1 = (h1 ^ (h1 >> 16)).wrapping_mul(2_246_822_507) ^ (h2 ^ (h2 >> 13)).wrapping_mul(3_266_489_909);
    h2 = (h2 ^ (h2 >> 16)).wrapping_mul(2_246_822_507) ^ (h1 ^ (h1 >> 13)).wrapping_mul(3_266_489_909);
    let value = 4_294_967_296u64 * u64::from(2_097_151 & h2) + u64::from(h1);
    base36(value)
}

fn base36(mut n: u64) -> String {
    if n == 0 {
        return "0".into();
    }
    let mut digits = Vec::new();
    while n > 0 {
        let d = (n % 36) as u8;
        digits.push(if d < 10 { b'0' + d } else { b'a' + d - 10 });
        n /= 36;
    }
    digits.reverse();
    String::from_utf8(digits).unwrap()
}

/// The revision of a (normalised) arrangement: equal arrangements have equal revisions.
pub fn layout_revision(layout: &LibraryLayout) -> String {
    let mut items_of: HashMap<&str, &[LayoutItem]> = HashMap::new();
    for group in &layout.groups {
        // JS `new Map(entries)`: a later duplicate replaces an earlier one.
        items_of.insert(group.id.as_str(), &group.items);
    }
    let mut seen: HashSet<String> = HashSet::new();
    fn write(items: &[LayoutItem], items_of: &HashMap<&str, &[LayoutItem]>, seen: &mut HashSet<String>) -> String {
        items
            .iter()
            .map(|item| match item {
                LayoutItem::Course(id) => format!("c:{id}"),
                LayoutItem::Group(id) if seen.contains(id) => format!("g:{id}"),
                LayoutItem::Group(id) => {
                    seen.insert(id.clone());
                    let inner = write(items_of.get(id.as_str()).copied().unwrap_or(&[]), items_of, seen);
                    format!("g:{id}({inner})")
                }
            })
            .collect::<Vec<_>>()
            .join("|")
    }
    format!("r{}", hash53(&write(&layout.order, &items_of, &mut seen)))
}
