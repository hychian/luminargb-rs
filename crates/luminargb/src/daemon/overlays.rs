//! Superposiciones efímeras: colores o efectos que mandan los clientes (CC) encima de la
//! escena. Caducan solas si no se renuevan y nunca se guardan.

use std::time::{Duration, Instant};

use lumina_core::scene::{ActiveOverlay, OverlayContent};

/// Lo más que dura una superposición sin renovarse.
pub const MAX_TTL_MS: u32 = 300_000;

#[derive(Default)]
pub struct OverlayStore {
    items: Vec<(ActiveOverlay, Instant)>,
    seq: u64,
    /// Sube con cada cambio (para que el motor reenvíe).
    pub generation: u64,
}

impl OverlayStore {
    pub fn set(
        &mut self,
        name: String,
        ttl_ms: u32,
        priority: u8,
        content: OverlayContent,
        now: Instant,
    ) {
        self.items.retain(|(o, _)| o.name != name);
        self.seq += 1;
        let until = now + Duration::from_millis(ttl_ms.min(MAX_TTL_MS).into());
        self.items.push((
            ActiveOverlay {
                name,
                priority,
                seq: self.seq,
                content,
            },
            until,
        ));
        self.generation += 1;
    }

    pub fn clear(&mut self, name: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|(o, _)| o.name != name);
        let changed = self.items.len() != before;
        if changed {
            self.generation += 1;
        }
        changed
    }

    /// Quita las caducadas; `true` si quitó alguna.
    pub fn purge(&mut self, now: Instant) -> bool {
        let before = self.items.len();
        self.items.retain(|(_, until)| *until > now);
        let changed = self.items.len() != before;
        if changed {
            self.generation += 1;
        }
        changed
    }

    pub fn active(&self) -> Vec<ActiveOverlay> {
        self.items.iter().map(|(o, _)| o.clone()).collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.items.iter().map(|(o, _)| o.name.clone()).collect()
    }

    pub fn next_expiry(&self) -> Option<Instant> {
        self.items.iter().map(|(_, u)| *u).min()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn content() -> OverlayContent {
        OverlayContent::Paint(Vec::new())
    }

    #[test]
    fn overlay_expires_without_renewal() {
        let t0 = Instant::now();
        let mut st = OverlayStore::default();
        st.set("a".into(), 100, 0, content(), t0);
        assert_eq!(st.active().len(), 1);
        assert!(!st.purge(t0 + Duration::from_millis(50)));
        assert!(
            st.purge(t0 + Duration::from_millis(150)),
            "caducó: hay cambio"
        );
        assert!(st.active().is_empty());
    }

    #[test]
    fn overlay_same_name_replaces() {
        let t0 = Instant::now();
        let mut st = OverlayStore::default();
        st.set("a".into(), 1000, 1, content(), t0);
        st.set("a".into(), 1000, 7, content(), t0);
        assert_eq!(st.active().len(), 1);
        assert_eq!(st.active()[0].priority, 7);
        st.clear("a");
        assert!(st.active().is_empty());
    }

    #[test]
    fn ttl_over_max_is_clamped_to_300000() {
        let t0 = Instant::now();
        let mut st = OverlayStore::default();
        st.set("a".into(), u32::MAX, 0, content(), t0);
        assert_eq!(st.next_expiry(), Some(t0 + Duration::from_millis(300_000)));
    }
}
