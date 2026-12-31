//! Composed configuration directories: the global catalog with the active domain and its projects.
use super::*;

/// What the views kept beside the current one may add up to, as serialized bytes.
const RETAINED_BYTES: usize = 32 * 1024 * 1024;
const RETAINED_VIEWS: usize = 8;

struct Entry {
    key: String,
    view: Arc<ConfigurationCatalogSnapshot>,
    bytes: usize,
}

/// Most recently used last. The current view always stays, whatever its size: composing it
/// again for every read costs far more than the memory.
#[derive(Default)]
pub(super) struct ConfigurationViews(Vec<Entry>);

impl ConfigurationViews {
    pub(super) fn get(&mut self, key: &str) -> Option<Arc<ConfigurationCatalogSnapshot>> {
        let entry = self
            .0
            .remove(self.0.iter().position(|entry| entry.key == key)?);
        let view = entry.view.clone();
        self.0.push(entry);
        Some(view)
    }

    pub(super) fn insert(
        &mut self,
        key: String,
        view: Arc<ConfigurationCatalogSnapshot>,
        bytes: usize,
    ) {
        self.0.retain(|entry| entry.key != key);
        self.0.push(Entry { key, view, bytes });
        while self.0.len() > 1
            && (self.0.len() > RETAINED_VIEWS
                || self.0.iter().map(|entry| entry.bytes).sum::<usize>() > RETAINED_BYTES)
        {
            self.0.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Arc<ConfigurationCatalogSnapshot> {
        Arc::new(ConfigurationCatalogSnapshot::new(Default::default(), 0, false).unwrap())
    }

    fn views(sizes: &[(&str, usize)]) -> ConfigurationViews {
        let mut views = ConfigurationViews::default();
        for (key, bytes) in sizes {
            views.insert((*key).into(), view(), *bytes);
        }
        views
    }

    #[test]
    fn the_current_view_stays_whatever_its_size() {
        let mut views = views(&[("small", 1), ("large", 2 * RETAINED_BYTES)]);
        assert!(views.get("large").is_some());
        assert!(views.get("small").is_none());
    }

    #[test]
    fn the_least_recently_used_view_leaves_first() {
        let third = RETAINED_BYTES / 3;
        let mut views = views(&[("a", third), ("b", third), ("c", third)]);
        assert!(views.get("a").is_some());
        views.insert("d".into(), view(), third);
        assert!(views.get("b").is_none());
        assert!(["a", "c", "d"].iter().all(|key| views.get(key).is_some()));
        for n in 0..RETAINED_VIEWS {
            views.insert(n.to_string(), view(), 1);
        }
        assert_eq!(views.0.len(), RETAINED_VIEWS);
    }
}
