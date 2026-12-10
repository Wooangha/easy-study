// A bounded image cache for the slide viewer: GPUI's default keeps every decoded image (81 slides at 1600 px ≈ 470 MB),
// this one keeps the most recently drawn `capacity` and frees the rest from the GPU atlas too.
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui_kit::*;

pub static DROPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub struct LruImageCache {
    capacity: usize,
    items: HashMap<u64, ImageCacheItem>,
    order: VecDeque<u64>,
}

impl LruImageCache {
    pub fn new(capacity: usize, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self { capacity, items: HashMap::new(), order: VecDeque::new() })
    }
}

impl ImageCache for LruImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let mut hasher = DefaultHasher::new();
        resource.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(pos) = self.order.iter().position(|k| *k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key);
        while self.order.len() > self.capacity {
            let old = self.order.pop_front().unwrap();
            if let Some(item) = self.items.remove(&old)
                && let Some(Ok(image)) = item.get()
            {
                DROPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                cx.drop_image(image, Some(window));
            }
        }
        self.items
            .entry(key)
            .or_insert_with(|| {
                LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                ImageCacheItem::new(resource, cx)
            })
            .use_image(window)
    }
}
