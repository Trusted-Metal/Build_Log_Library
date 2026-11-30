//! The adapters (IP-04 and the plans of the versions): **one folder for each on-disk version** (BL-VA-05), and the registration unit that each of them hands to
//! the registry.
//!
//! * **[`set`]** holds [`AdapterSet`], the registration unit of one version (BL-VA-03, BL-AR-10): its key, where its marker is, what it can do, and its
//!   reader, writer and patcher, each provided or declared unsupported. It is the only file here that is not a version.
//! * **A folder is a version.** Each one (the mock version, `mock/`, and V16 and V17, `v16/` and `v17/`, now; V18 with IP-05) holds that version's layout
//!   knowledge and nothing else, **reads every path relative to its mount** (decision D04-9), and **never names another version's module**; a guard scans
//!   the folders for it (phase 4E). Adding a version is a new folder and one line in the production list of the registry.
//! * **The code that versions share is not here.** Every folder of this one is a version, so it lives in `crate::toolkit` (IP-12 phase 12A), which names no layout and no version; a folder
//!   called `toolkit` is refused by a guard.
//! * **Internal:** hidden from the documentation; a consumer reaches an adapter only through the facade.

pub mod mock;
pub mod set;
pub mod v16;
pub mod v17;
pub mod v18;

pub use set::{AdapterSet, AdapterSetBuilder, MarkerPlace, ProbeFn, ReaderFn, Surface};
