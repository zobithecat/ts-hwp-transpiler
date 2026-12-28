//! HWPX (OWPML) codec — ZIP container of XMLs + BinData.
//!
//! Public surface:
//!   * [`HwpxReader`] — bytes → `IrDocument`; parses `Contents/
//!     section*.xml` into typed paragraphs/tables, other parts pass
//!     through `unknown_streams` verbatim.
//!   * [`HwpxWriter`] — still a stub; HWPX write needs a verbatim
//!     container strategy separate from the typed reader.

pub(crate) mod blank;
pub(crate) mod columns;
pub mod header_rewriter;
pub mod header_xml;
pub(crate) mod numbering;
pub mod reader;
pub mod section_writer;
pub mod section_xml;
pub(crate) mod shape;
pub mod skeleton;
pub mod writer;
pub mod zip_reader;
pub mod zip_writer;

pub use reader::HwpxReader;
pub use writer::HwpxWriter;
