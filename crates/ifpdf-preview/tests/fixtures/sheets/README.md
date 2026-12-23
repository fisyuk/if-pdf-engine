# Sheets of the preview tests

Synthetic. Written at the base `b83857e04` by the `layout` helper of
`crates/ifpdf-preview/src/tests.rs` as it stood there: page 1 of each input placed on a new
document as a form XObject by `Transfer::forms`, a group by `ifpdf_render::Composes`, saved with
`SaveOptions::default()`. The transfer of a page as a form moved to Edit, so the tests read
these files. A file is named after its test, `_<n>` for the n-th distinct sheet the test built.
No third-party resources.
