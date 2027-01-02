#![allow(dead_code)]

//! Self-tests for the fake harness fixture (`tests/fixtures/fake_harness.rs`),
//! included as a module so they run in the default suite.

#[path = "support/temp_dir.rs"]
mod temp_dir;

#[path = "fixtures/fake_harness.rs"]
mod fake_harness;
