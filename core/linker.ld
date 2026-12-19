/* Layout of the Kiln core in memory.
 *
 * The Limine boot protocol requires the core to live in the top 2 GiB of the
 * address space. Each kind of content gets its own page-aligned segment so
 * that code can be mapped read+execute, constants read-only and data
 * read+write. The `__kiln_*` symbols tell the core where each part is.
 */

OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)

PHDRS
{
    text   PT_LOAD FLAGS(5); /* read + execute */
    rodata PT_LOAD FLAGS(4); /* read */
    data   PT_LOAD FLAGS(6); /* read + write */
}

SECTIONS
{
    . = 0xffffffff80000000;

    __kiln_text_start = .;
    .text : {
        *(.text .text.*)
    } :text
    . = ALIGN(0x1000);
    __kiln_text_end = .;

    __kiln_rodata_start = .;
    .rodata : {
        *(.rodata .rodata.*)
        /* Addresses the compiler looks up indirectly. They are fixed at link
           time, so they can be read-only. */
        *(.got .got.*)
        /* The list of in-core tests, gathered from every module. */
        . = ALIGN(16);
        __kiln_tests_start = .;
        KEEP(*(.kiln_tests))
        __kiln_tests_end = .;
    } :rodata
    . = ALIGN(0x1000);
    __kiln_rodata_end = .;

    __kiln_data_start = .;
    .data : {
        *(.data .data.*)
        /* Boot loader requests: the loader scans between these two markers. */
        . = ALIGN(8);
        KEEP(*(.limine_requests_start))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end))
    } :data

    .bss : {
        *(.bss .bss.*)
        *(COMMON)
    } :data
    . = ALIGN(0x1000);
    __kiln_data_end = .;

    /* Not loaded into memory: information for debuggers and tools. The build
       treats any section not named in this file as an error, so that nothing
       can end up outside the three mapped parts above without being noticed. */
    .debug_abbrev 0 : { *(.debug_abbrev) }
    .debug_info 0 : { *(.debug_info) }
    .debug_aranges 0 : { *(.debug_aranges) }
    .debug_str 0 : { *(.debug_str) }
    .debug_frame 0 : { *(.debug_frame) }
    .debug_line 0 : { *(.debug_line) }
    .debug_line_str 0 : { *(.debug_line_str) }
    .debug_ranges 0 : { *(.debug_ranges) }
    .debug_rnglists 0 : { *(.debug_rnglists) }
    .debug_loc 0 : { *(.debug_loc) }
    .debug_loclists 0 : { *(.debug_loclists) }
    .debug_addr 0 : { *(.debug_addr) }
    .debug_str_offsets 0 : { *(.debug_str_offsets) }
    .debug_pubnames 0 : { *(.debug_pubnames) }
    .debug_pubtypes 0 : { *(.debug_pubtypes) }
    .debug_gdb_scripts 0 : { *(.debug_gdb_scripts) }
    .comment 0 : { *(.comment) }
    .symtab 0 : { *(.symtab) }
    .strtab 0 : { *(.strtab) }
    .shstrtab 0 : { *(.shstrtab) }

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
    }
}
