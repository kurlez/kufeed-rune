//! 每日推荐桌面客户端的协议、本地库与界面。

pub mod api;
pub mod creator;
pub mod dedupe;
pub mod demo;
pub mod html;
pub mod keys;
pub mod labels;
pub mod model;
pub mod paths;
pub mod people;
pub mod reader;
pub mod store;
pub mod sync;
pub mod ui;
pub mod verify;

pub use ui::{boot, view};
