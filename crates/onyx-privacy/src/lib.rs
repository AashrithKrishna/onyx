//! Pure logic for step 13a: clearing website data, zoom, find, HTTPS-first, error pages, the
//! back/forward menu, titles and basic-auth keys. No platform code lives here.

pub mod auth;
pub mod clear;
pub mod errors;
pub mod find;
pub mod https;
pub mod nav_menu;
pub mod signed_in;
pub mod sizes;
pub mod titles;
pub mod zoom;
