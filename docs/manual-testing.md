# Manual USB validation checklist

This checklist is prospective. No physical USB tests have been completed.

- [ ] Confirm the running system disk is absent or protected.
- [ ] Confirm internal, mounted, and ambiguous devices are protected.
- [ ] Confirm target model and capacity are displayed before confirmation.
- [ ] Unplug/replug during enumeration and verify identity refresh.
- [ ] Remove or replace a selected device before writing; operation must abort.
- [ ] Validate each documented Linux ISO/firmware combination.
- [ ] Validate Windows installer media, including images with large `install.wim`.
- [ ] Verify cancellation, flush, and written-data verification behavior.
- [ ] Confirm unsupported combinations explain why they are rejected.
- [ ] Record hardware, firmware mode, image digest, application version, and result.
