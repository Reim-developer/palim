//! Bounded byte and text passing through guest memory.
//!
//! Scalar calls cannot carry a document. A plugin that wants
//! text therefore exports a small, explicit convention:
//!
//! - `memory`: its linear memory;
//! - `palim_alloc(len: i32) -> i32`: reserve `len` bytes and
//!   return their offset, or a negative value on failure;
//! - the called function `(ptr: i32, len: i32) -> i64`: read
//!   the input at `ptr..ptr + len`, write its output into
//!   guest memory, and return it packed as
//!   `(out_ptr << 32) | out_len`;
//! - optionally `palim_free(ptr: i32, len: i32)`: release a
//!   buffer the host or the function allocated. When exported,
//!   the host calls it for both buffers before returning.
//!
//! Empty output is `out_len = 0` with any `out_ptr`,
//! including the allocator's -1 refusal spelling; there is
//! nothing to read or free.
//!
//! Nothing here is ambient: the host writes only into memory
//! the plugin allocated for this call, reads only the range
//! the plugin returned, and bounds both directions by
//! [`MAX_PLUGIN_BYTES`]. A plugin that returns an
//! out-of-bounds or oversized range gets an error, never a
//! host read past its memory. Text is UTF-8 in both
//! directions and is validated, never lossy-converted.

use wasmi::core::ValType;
use wasmi::{Extern, Func, Memory, Val};

use crate::host::{map_trap, Plugin};
use crate::policy::MAX_PLUGIN_BYTES;
use crate::{PluginError, Result};

/// Export name of the guest allocator in the text convention.
pub const ALLOC_EXPORT: &str = "palim_alloc";
/// Export name of the optional guest deallocator.
pub const FREE_EXPORT: &str = "palim_free";

impl Plugin {
    /// Whether `function` follows the byte/text convention:
    /// it takes `(i32, i32)` and returns one `i64`, and the
    /// module exports `memory` and `palim_alloc` with the
    /// required signatures.
    #[must_use]
    pub fn is_text_function(&self, function: &str) -> bool {
        self.text_parts(function).is_ok()
    }

    /// Calls a byte-convention function with `input` and
    /// returns the bytes it produced.
    ///
    /// The whole sequence -- allocate, call, free -- runs
    /// under one fresh fuel budget, so a plugin cannot spend
    /// the budget three times by splitting work across the
    /// allocator and the function.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::InvalidCall`] when the input
    /// exceeds [`MAX_PLUGIN_BYTES`], the convention exports
    /// are missing or mistyped, the allocator refuses or
    /// returns an out-of-bounds range, or the returned range
    /// is out of bounds or oversized. Traps and fuel
    /// exhaustion are reported as for scalar calls. When the
    /// output was read but `palim_free` then traps, the trap
    /// is reported and the output is discarded: a plugin
    /// whose allocator is broken is not silently trusted.
    pub fn call_bytes(&mut self, function: &str, input: &[u8]) -> Result<Vec<u8>> {
        if input.len() > MAX_PLUGIN_BYTES {
            return Err(PluginError::InvalidCall(format!(
                "input is {} bytes, at most {MAX_PLUGIN_BYTES} are passed to a plugin",
                input.len()
            )));
        }
        let parts = self.text_parts(function)?;
        self.refuel()?;

        let input_len = i32::try_from(input.len()).map_err(|_| {
            PluginError::InvalidCall("input does not fit the plugin ABI".to_owned())
        })?;
        /* Empty input needs no allocation: an allocator
         * may legitimately refuse a zero-length request
         * with -1, and that is not a failed call. */
        let input_ptr = if input.is_empty() {
            0
        } else {
            let ptr = call_alloc(self, parts.alloc, input_len)?;
            if let Err(error) = write_guest(self, parts.memory, ptr, input) {
                /* The allocator handed back a range the host
                 * cannot write (out of bounds, or past the
                 * memory's current size): release it before
                 * returning, or every failed call leaks one
                 * guest allocation. The write error is the
                 * one reported; a free that also traps does
                 * not mask it. */
                if let Some(free) = &parts.free {
                    let _ = free.call(
                        &mut self.store,
                        &[Val::I32(ptr), Val::I32(input_len)],
                        &mut [],
                    );
                }
                return Err(error);
            }
            ptr
        };

        let packed = call_packed(self, parts.function, input_ptr, input_len);
        let output = packed.and_then(|packed| read_packed(self, parts.memory, packed));
        /* Free both buffers even when the call failed, so a
         * trapping transform does not leak guest memory on
         * every attempt. The output range is known only when
         * the call returned one in bounds. */
        let freed = free_buffers(self, &parts, input_ptr, input_len, output.as_ref().ok());
        match (output, freed) {
            (Ok((_, bytes)), Ok(())) => Ok(bytes),
            (Ok(_), Err(error)) | (Err(error), _) => Err(error),
        }
    }

    /// Calls a text-convention function. As
    /// [`Plugin::call_bytes`], plus UTF-8 validation of the
    /// output; invalid UTF-8 is an error, never a lossy
    /// conversion.
    ///
    /// # Errors
    ///
    /// As [`Plugin::call_bytes`].
    pub fn call_text(&mut self, function: &str, text: &str) -> Result<String> {
        let bytes = self.call_bytes(function, text.as_bytes())?;
        String::from_utf8(bytes).map_err(|_| {
            PluginError::InvalidCall("plugin returned text that is not valid UTF-8".to_owned())
        })
    }

    fn text_parts(&self, function: &str) -> Result<TextParts> {
        let Some(Extern::Memory(memory)) = self.instance.get_export(&self.store, "memory") else {
            return Err(PluginError::InvalidCall(
                "plugin does not export its memory".to_owned(),
            ));
        };
        let alloc = export_func(self, ALLOC_EXPORT, &[ValType::I32], &[ValType::I32])?;
        let function = export_func(
            self,
            function,
            &[ValType::I32, ValType::I32],
            &[ValType::I64],
        )?;
        /* palim_free is optional, but when present it must
         * have the convention signature; a mistyped export
         * with that name is a plugin bug, not an absence. */
        let free = match self.instance.get_func(&self.store, FREE_EXPORT) {
            Some(_) => Some(export_func(
                self,
                FREE_EXPORT,
                &[ValType::I32, ValType::I32],
                &[],
            )?),
            None => None,
        };
        Ok(TextParts {
            memory,
            alloc,
            function,
            free,
        })
    }
}

struct TextParts {
    memory: Memory,
    alloc: Func,
    function: Func,
    free: Option<Func>,
}

fn export_func(
    plugin: &Plugin,
    name: &str,
    params: &[ValType],
    results: &[ValType],
) -> Result<Func> {
    let func = plugin
        .instance
        .get_func(&plugin.store, name)
        .ok_or_else(|| {
            PluginError::InvalidCall(format!("plugin has no exported function {name:?}"))
        })?;
    let ty = func.ty(&plugin.store);
    if ty.params() != params || ty.results() != results {
        return Err(PluginError::InvalidCall(format!(
            "plugin export {name:?} does not have the text convention signature"
        )));
    }
    Ok(func)
}

fn call_alloc(plugin: &mut Plugin, alloc: Func, len: i32) -> Result<i32> {
    let mut outputs = [Val::I32(0)];
    alloc
        .call(&mut plugin.store, &[Val::I32(len)], &mut outputs)
        .map_err(|error| map_trap(&error))?;
    match outputs[0] {
        Val::I32(ptr) if ptr >= 0 => Ok(ptr),
        _ => Err(PluginError::InvalidCall(
            "plugin allocator refused the input buffer".to_owned(),
        )),
    }
}

fn write_guest(plugin: &mut Plugin, memory: Memory, ptr: i32, input: &[u8]) -> Result<()> {
    let offset = usize::try_from(ptr).map_err(|_| out_of_bounds())?;
    memory
        .write(&mut plugin.store, offset, input)
        .map_err(|_| out_of_bounds())
}

fn call_packed(plugin: &mut Plugin, function: Func, ptr: i32, len: i32) -> Result<i64> {
    let mut outputs = [Val::I64(0)];
    function
        .call(
            &mut plugin.store,
            &[Val::I32(ptr), Val::I32(len)],
            &mut outputs,
        )
        .map_err(|error| map_trap(&error))?;
    match outputs[0] {
        Val::I64(packed) => Ok(packed),
        _ => Err(PluginError::InvalidCall(
            "plugin returned a non-integer packed range".to_owned(),
        )),
    }
}

/// Reads the packed output range, returning it with the bytes
/// so the caller can free exactly that range.
fn read_packed(plugin: &Plugin, memory: Memory, packed: i64) -> Result<((i32, i32), Vec<u8>)> {
    /* The packed range is two unsigned halves, not a signed
     * quantity: bit-cast, never range-check. A plugin
     * spelling empty output as (ptr = -1, len = 0) packs a
     * negative i64, and rejecting it would contradict the
     * empty-output rule below. */
    let packed = u64::from_ne_bytes(packed.to_ne_bytes());
    let ptr = u32::try_from(packed >> 32).map_err(|_| out_of_bounds())?;
    let len = u32::try_from(packed & 0xffff_ffff).map_err(|_| out_of_bounds())?;
    /* Empty output may carry any pointer, including the
     * allocator's -1 refusal spelling; there is nothing to
     * read or free. */
    if len == 0 {
        return Ok(((0, 0), Vec::new()));
    }
    let len_usize = usize::try_from(len).map_err(|_| out_of_bounds())?;
    if len_usize > MAX_PLUGIN_BYTES {
        return Err(PluginError::InvalidCall(format!(
            "plugin returned {len_usize} bytes, at most {MAX_PLUGIN_BYTES} are accepted"
        )));
    }
    let mut bytes = vec![0u8; len_usize];
    memory
        .read(
            &plugin.store,
            usize::try_from(ptr).map_err(|_| out_of_bounds())?,
            &mut bytes,
        )
        .map_err(|_| out_of_bounds())?;
    let range = (
        i32::try_from(ptr).map_err(|_| out_of_bounds())?,
        i32::try_from(len).map_err(|_| out_of_bounds())?,
    );
    Ok((range, bytes))
}

fn free_buffers(
    plugin: &mut Plugin,
    parts: &TextParts,
    input_ptr: i32,
    input_len: i32,
    output: Option<&((i32, i32), Vec<u8>)>,
) -> Result<()> {
    let Some(free) = &parts.free else {
        return Ok(());
    };
    let mut ranges = Vec::new();
    if input_len > 0 {
        ranges.push((input_ptr, input_len));
    }
    if let Some(((ptr, len), _)) = output {
        /* An in-place transform returns its input buffer;
         * freeing it twice would corrupt the guest heap.
         * An empty output owns no buffer: its range is the
         * (0, 0) placeholder, and freeing that would hand
         * the guest allocator a pointer it never issued. */
        if *len > 0 && (*ptr, *len) != (input_ptr, input_len) {
            ranges.push((*ptr, *len));
        }
    }
    for (ptr, len) in ranges {
        free.call(&mut plugin.store, &[Val::I32(ptr), Val::I32(len)], &mut [])
            .map_err(|error| map_trap(&error))?;
    }
    Ok(())
}

fn out_of_bounds() -> PluginError {
    PluginError::InvalidCall("plugin memory range is out of bounds".to_owned())
}
