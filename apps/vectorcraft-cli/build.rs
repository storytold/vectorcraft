//! Windows only: the stack of the first thread.

#[path = "../vectorcraft/windows_stack.rs"]
mod windows_stack;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../vectorcraft/windows_stack.rs");
    windows_stack::reserve();
}
