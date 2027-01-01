//! The configuration records of one state. Copying a state copies pointers; a record is copied
//! when somebody changes it, so no state ever sees a change that was made to another.
use crate::*;
use std::{
    collections::HashMap,
    ops::{Index, IndexMut},
    sync::{Arc, OnceLock},
};

#[derive(Default)]
pub struct ConfigurationRecords {
    rows: Vec<Arc<ConfigurationRecord>>,
    /// Position by id, for states that are looked up far more often than changed.
    index: OnceLock<HashMap<Id, usize>>,
}

impl ConfigurationRecords {
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn iter(&self) -> Iter<'_> {
        self.rows.iter().map(as_record as fn(_) -> _)
    }
    /// Every record that is visited is copied if another state holds it too.
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        self.changed().iter_mut().map(Arc::make_mut as fn(_) -> _)
    }
    pub fn last(&self) -> Option<&ConfigurationRecord> {
        self.rows.last().map(as_record)
    }
    pub fn last_mut(&mut self) -> Option<&mut ConfigurationRecord> {
        self.changed().last_mut().map(Arc::make_mut)
    }
    pub fn push(&mut self, record: ConfigurationRecord) {
        self.changed().push(Arc::new(record));
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&ConfigurationRecord) -> bool) {
        self.changed().retain(|record| keep(record));
    }
    /// Makes `get` independent of the number of records until the next change.
    pub fn build_index(&self) {
        self.index.get_or_init(|| {
            let mut index = HashMap::with_capacity(self.rows.len());
            for (at, record) in self.rows.iter().enumerate() {
                index.entry(record.id.clone()).or_insert(at);
            }
            index
        });
    }
    /// The first record with this id.
    pub fn get(&self, id: &str) -> Option<&ConfigurationRecord> {
        match self.index.get() {
            Some(index) => index.get(id).map(|at| &*self.rows[*at]),
            None => self.iter().find(|record| record.id == id),
        }
    }
    /// Lets a cache replace records by equal ones that other states already hold.
    pub fn share(
        &mut self,
        mut equal: impl FnMut(&Arc<ConfigurationRecord>) -> Arc<ConfigurationRecord>,
    ) {
        for row in &mut self.rows {
            let shared = equal(row);
            debug_assert_eq!(*row, shared);
            *row = shared;
        }
    }
    fn changed(&mut self) -> &mut Vec<Arc<ConfigurationRecord>> {
        self.index.take();
        &mut self.rows
    }
}

fn as_record(row: &Arc<ConfigurationRecord>) -> &ConfigurationRecord {
    row
}
pub type Iter<'a> = std::iter::Map<
    std::slice::Iter<'a, Arc<ConfigurationRecord>>,
    fn(&'a Arc<ConfigurationRecord>) -> &'a ConfigurationRecord,
>;
pub type IterMut<'a> = std::iter::Map<
    std::slice::IterMut<'a, Arc<ConfigurationRecord>>,
    fn(&'a mut Arc<ConfigurationRecord>) -> &'a mut ConfigurationRecord,
>;
pub type IntoIter = std::iter::Map<
    std::vec::IntoIter<Arc<ConfigurationRecord>>,
    fn(Arc<ConfigurationRecord>) -> ConfigurationRecord,
>;

impl Clone for ConfigurationRecords {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows.clone(),
            index: OnceLock::new(),
        }
    }
}
impl PartialEq for ConfigurationRecords {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
    }
}
impl std::fmt::Debug for ConfigurationRecords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
impl Index<usize> for ConfigurationRecords {
    type Output = ConfigurationRecord;
    fn index(&self, at: usize) -> &ConfigurationRecord {
        &self.rows[at]
    }
}
impl IndexMut<usize> for ConfigurationRecords {
    fn index_mut(&mut self, at: usize) -> &mut ConfigurationRecord {
        Arc::make_mut(&mut self.changed()[at])
    }
}
impl From<Vec<ConfigurationRecord>> for ConfigurationRecords {
    fn from(records: Vec<ConfigurationRecord>) -> Self {
        records.into_iter().collect()
    }
}
impl FromIterator<ConfigurationRecord> for ConfigurationRecords {
    fn from_iter<T: IntoIterator<Item = ConfigurationRecord>>(records: T) -> Self {
        Self {
            rows: records.into_iter().map(Arc::new).collect(),
            index: OnceLock::new(),
        }
    }
}
impl Extend<ConfigurationRecord> for ConfigurationRecords {
    fn extend<T: IntoIterator<Item = ConfigurationRecord>>(&mut self, records: T) {
        self.changed().extend(records.into_iter().map(Arc::new));
    }
}
impl IntoIterator for ConfigurationRecords {
    type Item = ConfigurationRecord;
    type IntoIter = IntoIter;
    fn into_iter(self) -> IntoIter {
        self.rows
            .into_iter()
            .map(Arc::unwrap_or_clone as fn(_) -> _)
    }
}
impl<'a> IntoIterator for &'a ConfigurationRecords {
    type Item = &'a ConfigurationRecord;
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}
impl<'a> IntoIterator for &'a mut ConfigurationRecords {
    type Item = &'a mut ConfigurationRecord;
    type IntoIter = IterMut<'a>;
    fn into_iter(self) -> IterMut<'a> {
        self.iter_mut()
    }
}
impl Serialize for ConfigurationRecords {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}
impl<'de> Deserialize<'de> for ConfigurationRecords {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        Vec::<ConfigurationRecord>::deserialize(deserializer).map(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: &str, name: &str) -> ConfigurationRecord {
        ConfigurationRecord {
            id: id.into(),
            r#type: "role".into(),
            definition_id: id.into(),
            scope: Scope::global(),
            name: name.into(),
            version: 1,
            supersedes: None,
            content_hash: String::new(),
            refs: Default::default(),
            data: json!({"name": name}),
            immutable: true,
            revision: 1,
            created_at: 0,
        }
    }

    #[test]
    fn a_change_in_one_state_never_reaches_a_state_that_shares_the_record() {
        let original: ConfigurationRecords = vec![record("a", "A"), record("b", "B")].into();
        let mut copy = original.clone();
        assert!(std::ptr::eq(&original[0], &copy[0]), "copied by pointer");
        copy[0].name = "changed".into();
        for row in &mut copy {
            row.revision += 1;
        }
        copy.last_mut().unwrap().data["name"] = json!("changed");
        assert_eq!(original[0], record("a", "A"));
        assert_eq!(original[1], record("b", "B"));
        assert_eq!((copy[0].revision, copy[1].revision), (2, 2));
        assert_ne!(original, copy);
    }

    #[test]
    fn a_lookup_answers_from_the_current_records_with_and_without_an_index() {
        let mut records: ConfigurationRecords = vec![record("a", "first"), record("a", "second")]
            .into_iter()
            .collect();
        assert_eq!(records.get("a").unwrap().name, "first");
        records.build_index();
        assert_eq!(records.get("a").unwrap().name, "first");
        records.push(record("b", "B"));
        assert_eq!(records.get("b").unwrap().name, "B");
        records.build_index();
        records.retain(|row| row.id != "a");
        assert!(records.get("a").is_none());
        records.build_index();
        records[0].id = "c".into();
        assert!(records.get("b").is_none() && records.get("c").is_some());
    }

    #[test]
    fn the_stored_form_is_the_list_of_records() {
        let records: ConfigurationRecords = vec![record("a", "A")].into();
        let stored = json!(records);
        assert_eq!(stored, json!([record("a", "A")]));
        assert_eq!(
            serde_json::from_value::<ConfigurationRecords>(stored).unwrap(),
            records
        );
    }
}
