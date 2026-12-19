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

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
    }
}
