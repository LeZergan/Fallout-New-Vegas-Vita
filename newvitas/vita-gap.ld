/* vita-elf-create appends the module's SCE data after the end of the code segment and fails
   ("segment 1 overlaps") when the data segment starts less than that data after it (4,664 bytes on
   2026-12-26; it grows with the system functions used, and the tool may crash instead of saying so).
   Start the data segment at least four pages past the end of the code instead. */
SECTIONS
{
  . = ALIGN(0x1000) + 0x4000;
}
INSERT AFTER .eh_frame;
