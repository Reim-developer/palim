# Fuzzing

Targets cover the untrusted-input boundaries: encoding
detection, three-way merge and piece-table edits, the SQL
read/write guard, and plugin manifest/Wasm loading.

```sh
cargo install cargo-fuzz --locked
cargo +nightly fuzz run sql_guard -- -max_total_time=60
```

Seed inputs live in `corpus/<target>/`. A crash writes a
reproducer to `artifacts/<target>/`; minimize it with
`cargo +nightly fuzz tmin <target> <artifact>` and add the
minimized input to the corpus with a regression test.
