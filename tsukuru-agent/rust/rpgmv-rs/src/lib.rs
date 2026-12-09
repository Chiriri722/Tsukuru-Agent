//! Native RPG Maker MV and MZ translation workflows.

pub mod apply;
pub mod extract;
pub mod formats;
mod game_json;
pub mod recovery;
pub mod review;
pub mod validation;

#[derive(Clone, Copy, Debug)]
pub enum Progress<'a> {
    Percent(f64),
    Tag(&'a str),
    Warning(&'a str),
}

pub type Observer<'a> = dyn Fn(Progress<'_>) + 'a;
