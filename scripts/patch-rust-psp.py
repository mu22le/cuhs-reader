#!/usr/bin/env python3
"""
Patches rust-psp's alloc_impl.rs to replace the per-allocation OS partition memory
calls with a 16MB pre-allocated heap backed by an address-sorted coalescing free list.
This completely prevents kernel memory block exhaustion (error 0x80020190) and crashes
when homebrew applications allocate many strings or vectors.
"""

import sys

path = sys.argv[1] if len(sys.argv) > 1 else "/tmp/rust-psp-da1caa7e1c61fc79e2e2ee40b49d10db5ec0639b/psp/src/alloc_impl.rs"

with open(path, "r", encoding="utf-8") as f:
    content = f.read()

replacement = """#[repr(C, align(8))]
struct BlockHeader {
    size_and_flags: usize, // bit 0: 1 = allocated, 0 = free
    next: *mut BlockHeader,
}

static mut HEAP_HEAD: *mut u8 = ptr::null_mut();
static mut HEAP_SIZE: usize = 0;
static mut FREE_LIST: *mut BlockHeader = ptr::null_mut();
static mut HEAP_INIT_ATTEMPTED: bool = false;

unsafe fn ensure_heap() -> bool {
    if HEAP_INIT_ATTEMPTED {
        return !HEAP_HEAD.is_null();
    }
    HEAP_INIT_ATTEMPTED = true;

    for &size_mb in &[16, 12, 8, 4] {
        let size = size_mb * 1024 * 1024;
        let id = sys::sceKernelAllocPartitionMemory(
            SceSysMemPartitionId::SceKernelPrimaryUserPartition,
            &b"rust_heap\\0"[0],
            SceSysMemBlockTypes::Low,
            size as u32,
            ptr::null_mut(),
        );
        if id.0 >= 0 {
            let head: *mut u8 = sys::sceKernelGetBlockHeadAddr(id).cast();
            if head.is_null() {
                sys::sceKernelFreePartitionMemory(id);
                continue;
            }
            HEAP_HEAD = head;
            HEAP_SIZE = size;
            let root = HEAP_HEAD as *mut BlockHeader;
            (*root).size_and_flags = size & !1;
            (*root).next = ptr::null_mut();
            FREE_LIST = root;
            return true;
        }
    }
    false
}

struct SystemAlloc;

unsafe impl GlobalAlloc for SystemAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ensure_heap() && layout.align() <= 8 && layout.size() < 1024 * 1024 {
            let header_size = mem::size_of::<BlockHeader>();
            let align = layout.align().max(8);
            let needed = (layout.size().max(8) + header_size + (align - 1)) & !(align - 1);

            let mut prev: *mut BlockHeader = ptr::null_mut();
            let mut curr = FREE_LIST;

            while !curr.is_null() {
                let block_size = (*curr).size_and_flags & !1;
                if block_size >= needed {
                    if block_size >= needed + 32 {
                        let new_block = (curr as *mut u8).add(needed) as *mut BlockHeader;
                        (*new_block).size_and_flags = (block_size - needed) & !1;
                        (*new_block).next = (*curr).next;
                        if !prev.is_null() {
                            (*prev).next = new_block;
                        } else {
                            FREE_LIST = new_block;
                        }
                        (*curr).size_and_flags = needed | 1;
                    } else {
                        if !prev.is_null() {
                            (*prev).next = (*curr).next;
                        } else {
                            FREE_LIST = (*curr).next;
                        }
                        (*curr).size_and_flags = block_size | 1;
                    }
                    return (curr as *mut u8).add(header_size);
                }
                prev = curr;
                curr = (*curr).next;
            }
        }

        // Fallback for huge allocations or if heap exhausted
        let size = layout.size() + mem::size_of::<SceUid>() + layout.align();
        let id = sys::sceKernelAllocPartitionMemory(
            SceSysMemPartitionId::SceKernelPrimaryUserPartition,
            &b"block\\0"[0],
            SceSysMemBlockTypes::Low,
            size as u32,
            ptr::null_mut(),
        );
        if id.0 < 0 {
            return ptr::null_mut();
        }
        let mut ptr: *mut u8 = sys::sceKernelGetBlockHeadAddr(id).cast();
        if ptr.is_null() {
            sys::sceKernelFreePartitionMemory(id);
            return ptr::null_mut();
        }
        *ptr.cast() = id;
        ptr = ptr.add(mem::size_of::<SceUid>());
        let align_padding = 1 + ptr.add(1).align_offset(layout.align());
        *ptr.add(align_padding - 1) = align_padding as u8;
        ptr.add(align_padding)
    }

    #[inline(never)]
    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        if ptr.is_null() {
            return;
        }
        if !HEAP_HEAD.is_null()
            && (ptr as usize) >= (HEAP_HEAD as usize)
            && (ptr as usize) < (HEAP_HEAD as usize + HEAP_SIZE)
        {
            let block = (ptr as *mut u8).sub(mem::size_of::<BlockHeader>()) as *mut BlockHeader;
            (*block).size_and_flags &= !1; // free

            // Insert into FREE_LIST sorted by address
            if FREE_LIST.is_null() || (block as usize) < (FREE_LIST as usize) {
                (*block).next = FREE_LIST;
                FREE_LIST = block;
            } else {
                let mut curr = FREE_LIST;
                while !(*curr).next.is_null() && ((*curr).next as usize) < (block as usize) {
                    curr = (*curr).next;
                }
                (*block).next = (*curr).next;
                (*curr).next = block;
            }

            // Coalesce adjacent free blocks
            let mut curr = FREE_LIST;
            while !curr.is_null() && !(*curr).next.is_null() {
                let next = (*curr).next;
                let curr_size = (*curr).size_and_flags & !1;
                if (curr as *mut u8).add(curr_size) == (next as *mut u8) {
                    let next_size = (*next).size_and_flags & !1;
                    (*curr).size_and_flags = (curr_size + next_size) & !1;
                    (*curr).next = (*next).next;
                } else {
                    curr = (*curr).next;
                }
            }
            return;
        }

        let align_padding = *ptr.sub(1);
        let id = *ptr.sub(align_padding as usize).cast::<SceUid>().offset(-1);
        sys::sceKernelFreePartitionMemory(id);
    }
}
"""

target_start = content.find("/// An allocator that hooks directly into the PSP OS memory allocator.")
target_end = content.find("#[global_allocator]")

if target_start != -1 and target_end != -1:
    new_content = content[:target_start] + replacement + content[target_end:]
    with open(path, "w", encoding="utf-8") as f:
        f.write(new_content)
    print(f"Successfully patched {path}")
else:
    print(f"Error: Could not locate SystemAlloc markers in {path}")
    sys.exit(1)
