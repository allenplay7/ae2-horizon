// Horizon Infinity: index the server crafting list in bounded batches.
// Lookups do not hold a lock while the terminal calls back into the game.
use mod_api::{Host, Recipe};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn find(host: &dyn Host, kind: &str, id: &str) -> Option<Recipe> {
    host.recipes_of_type(kind).iter().find(|r| r.id == id).cloned()
}

#[cfg(target_arch = "wasm32")]
pub(crate) use index::{advance, find, invalidate, request, reset};

#[cfg(target_arch = "wasm32")]
mod index {
    use super::*;
    use mod_api::wire::{guest, Reader, Wire, Writer, WireError};
    use std::sync::{Arc, Mutex};

    const CRAFTING: &str = "minecraft:crafting";
    struct Encoded(Vec<u8>);
    impl Wire for Encoded {
        const MIN: usize = 4;
        const LAYOUT_SEED: u64 = <Arc<[Recipe]> as Wire>::LAYOUT_SEED;
        fn put(&self, out: &mut Writer) { out.put_bytes(&self.0); }
        fn take(r: &mut Reader<'_>) -> Result<Self, WireError> {
            Ok(Self(r.take_bytes(r.rest().len())?.to_vec()))
        }
    }

    struct Index {
        buf: Vec<u8>,
        offset: usize,
        count: usize,
        // Keep only exact boundaries, not thousands of decoded ingredients.
        entries: std::collections::HashMap<String, (usize, usize)>,
    }

    impl Index {
        fn read() -> Result<Self, WireError> {
            // Horizon 0342a42 SDK, same signature as Host::recipes_of_type.
            #[link(wasm_import_module = "horizon")]
            unsafe extern "C" {
                #[link_name = "Host::recipes_of_type#06a126ed8dfbaa69"]
                fn read_kind(input: *const u8, len: u32, out: *mut u8, cap: u32) -> u32;
            }
            let mut args = guest::begin();
            args.put(CRAFTING);
            // SAFETY: host_via owns both buffers and manages oversized replies.
            // The synchronous SDK call retains neither pointer.
            let reply = guest::host_via(|p, len, q, cap| unsafe { read_kind(p, len, q, cap) }, args);
            let Encoded(buf) = reply.take()?;
            let mut r = Reader::new(&buf);
            let count = r.take_len(Recipe::MIN)?;
            let offset = buf.len() - r.rest().len();
            Ok(Self { buf, offset, count, entries: Default::default() })
        }

        fn step(&mut self, host: &dyn mod_api::ServerHost) -> Result<(), WireError> {
            let mut r = Reader::new(&self.buf[self.offset..]);
            for n in 0..self.count.min(128) {
                if n > 0 && n % 32 == 0 && !host.server_has_time() { break; }
                let recipe = r.take::<Recipe>()?;
                let end = self.buf.len() - r.rest().len();
                self.entries.entry(recipe.id).or_insert((self.offset, end));
                self.offset = end;
                self.count -= 1;
            }
            if self.count == 0 && !r.rest().is_empty() { return Err(WireError::Trailing); }
            Ok(())
        }
    }

    struct State {
        requested: bool,
        dirty: bool,
        deferred: u8,
        index: Option<Index>,
    }

    const EMPTY: State = State { requested: false, dirty: true, deferred: 0, index: None };
    static STATE: Mutex<State> = Mutex::new(EMPTY);

    pub(crate) fn reset() { *STATE.lock().unwrap() = EMPTY; }
    pub(crate) fn invalidate() {
        let mut state = STATE.lock().unwrap();
        state.dirty = true;
        state.index = None;
        state.deferred = 0;
    }
    pub(crate) fn request() { STATE.lock().unwrap().requested = true; }

    pub(crate) fn advance(host: &dyn mod_api::ServerHost) {
        let mut state = STATE.lock().unwrap();
        // The host serializes the entire list in one synchronous call. Never
        // start that work just because a world loaded or a player joined.
        if !state.requested { return; }
        if state.dirty {
            // Give a busy server a few ticks to catch up without starving transfers.
            if state.deferred < 12 && !host.server_has_time() {
                state.deferred += 1;
                return;
            }
            state.deferred = 0;
            let Ok(new) = Index::read() else { *state = EMPTY; return };
            // Invalidation drops stale recipe IDs, even when no terminal is open.
            state.index = Some(new);
            state.dirty = false;
            return;
        }
        if let Some(index) = state.index.as_mut() {
            if index.step(host).is_err() { *state = EMPTY; return; }
            if index.count == 0 { state.requested = false; }
        }
    }

    pub(crate) fn find(host: &dyn Host, kind: &str, id: &str) -> Option<Recipe> {
        if kind != CRAFTING {
            return host.recipes_of_type(kind).iter().find(|r| r.id == id).cloned();
        }
        let mut state = STATE.lock().unwrap();
        if state.dirty {
            state.requested = true;
            return None;
        }
        let index = state.index.as_ref()?;
        let &(start, end) = index.entries.get(id)?;
        let mut reader = Reader::new(&index.buf[start..end]);
        let recipe = reader.take::<Recipe>().ok()?;
        (reader.rest().is_empty() && recipe.id == id).then_some(recipe)
    }
}
