// SPDX-License-Identifier: AGPL-3.0-only
//! [`PictureError`]: why the pictures could not be made.

use std::error::Error;
use std::fmt;
use std::path::PathBuf;

/// An error of any of the libraries used.
type Cause = Box<dyn Error + Send + Sync>;

/// Why the pictures could not be made. `main` returns it, and Rust then prints its `Debug`
/// form, so that form is written to be read.
pub enum PictureError {
    /// This platform has no headless renderer.
    NoRenderer,
    /// The platform has a headless renderer, but it did not start.
    RendererFailed { source: Cause },
    /// The folder for the pictures could not be made.
    Folder { folder: PathBuf, source: std::io::Error },
    /// A step of making one picture failed.
    Step { picture: String, step: &'static str, source: Cause },
    /// A picture has one colour all over.
    Blank { picture: String },
}

impl PictureError {
    /// `step` of making `picture` (`<screen>-<theme>`) failed with `source`.
    pub fn step(picture: &str, step: &'static str, source: impl Into<Cause>) -> Self {
        Self::Step { picture: picture.to_owned(), step, source: source.into() }
    }
}

impl fmt::Debug for PictureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRenderer => formatter.write_str(
                "this platform has no headless renderer, so no picture was made; \
                 run this on Linux, or in WSL on Windows",
            ),
            Self::RendererFailed { source } => {
                formatter.write_str(
                    "the headless renderer did not start (on Linux it needs a Vulkan adapter, \
                     such as the software one in mesa-vulkan-drivers): ",
                )?;
                write_chain(formatter, source.as_ref())
            }
            Self::Folder { folder, source } => {
                write!(formatter, "the folder {} could not be made: ", folder.display())?;
                write_chain(formatter, source)
            }
            Self::Step { picture, step, source } => {
                write!(formatter, "the picture {picture} failed at {step}: ")?;
                write_chain(formatter, source.as_ref())
            }
            Self::Blank { picture } => {
                write!(formatter, "the picture {picture} is blank: every pixel has the same colour")
            }
        }
    }
}

/// Writes `error` and what caused it, outermost first.
fn write_chain(formatter: &mut fmt::Formatter<'_>, error: &(dyn Error + 'static)) -> fmt::Result {
    write!(formatter, "{error}")?;
    let mut cause = error.source();
    while let Some(inner) = cause {
        write!(formatter, ": {inner}")?;
        cause = inner.source();
    }
    Ok(())
}
