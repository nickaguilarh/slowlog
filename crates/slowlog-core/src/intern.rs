//! Intern de cadenas (usuarios, hosts, bases).

use std::collections::HashMap;

#[derive(Default, Debug, Clone)]
pub struct Interner {
    map: HashMap<String, u32>,
    names: Vec<String>,
}

impl Interner {
    /// Id de `text`. Con `cap` ids ya usados, el exceso se agrupa en el último id.
    pub fn intern(&mut self, text: &str, cap: usize) -> u32 {
        if let Some(&id) = self.map.get(text) {
            return id;
        }
        if self.names.len() >= cap {
            return (cap - 1) as u32;
        }
        let id = self.names.len() as u32;
        self.names.push(text.to_string());
        self.map.insert(text.to_string(), id);
        id
    }

    pub fn find(&self, text: &str) -> Option<u32> {
        self.map.get(text).copied()
    }

    pub fn name(&self, id: u32) -> &str {
        self.names.get(id as usize).map_or("", String::as_str)
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}
