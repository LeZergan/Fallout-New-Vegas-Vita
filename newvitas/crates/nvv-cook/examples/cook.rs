// Fallout: New Vegas for the PS Vita. SPDX-License-Identifier: GPL-3.0-or-later
//! `nvv-cook` with the memory the cooker's one program has (`nvv_cook::blocks`): how long a step takes there.
#[global_allocator]
static MEMORY: nvv_cook::blocks::Blocks = nvv_cook::blocks::Blocks::new();

fn main() {
    nvv_cook::blocks::for_meshes();
    nvv_cook::cook::main();
}
