//! scilit finds, connects, stores and cites scholarly papers.
//!
//! One library does the work. The command line, the REST service, the web page and the MCP
//! server for assistants are thin layers that call [`engine::Engine`] and show what it returns.
//!
//! The pipeline, in the order of the modules:
//!
//! 1. [`intent`] reads the words of a request.
//! 2. [`sources`] asks the services, all at once, through the one door in [`net`].
//! 3. [`merge`] joins what they say about the same work.
//! 4. [`rank`] orders the works by citations and by closeness to the topic, where closeness also
//!    comes from what the on-topic works cite.
//! 5. [`store`] keeps works, records, links and runs in one file.
//!
//! Beside the pipeline: [`pick`] reads which works a person points at, and [`fulltext`] is the
//! shape in which every reader hands on the text of a paper.

pub mod cli;
pub mod engine;
pub mod error;
pub mod fulltext;
pub mod ids;
pub mod intent;
pub mod merge;
pub mod model;
pub mod net;
pub mod pick;
pub mod rank;
pub mod sources;
pub mod store;
pub mod text;

pub use error::{Error, Result};
