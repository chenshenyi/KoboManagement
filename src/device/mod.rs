//! Kobo 裝置本身：磁碟結構、讀寫 KoboReader.sqlite 與 Kobo eReader.conf、把書庫狀態排成文字。

pub mod conf;
pub mod database;
pub mod eject;
pub mod info;
pub mod layout;
pub mod library;
pub mod natural;
pub mod notes;
pub mod reading;
pub mod report;
pub mod snapshot;
