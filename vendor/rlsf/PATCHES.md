# S31 TLSF statistics

The source is the crates.io `rlsf 0.2.3` archive, SHA-256
`07393724337be2ee43a9d86164df4505746874a3fa65913374bc6d6a92314362`.
The manifest is the upstream Cargo.toml.orig with the optional
`free-list-stats` feature added.

With that feature, the allocator counts physical free bytes and blocks at free-list
insertion and removal, including the optimized removal of the head during allocation.
The largest-payload query examines the highest occupied size class via the existing
bitmaps and checks the exact sizes in that class. The allocator keeps its existing
block layout, alignment, coalescing and allocation order. The OS allocator tests
compare these results against the independent upstream physical-block iterator.
