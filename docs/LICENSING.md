# Licensing and provenance audit

The project is Apache-2.0. Preserve original notices for any copied or translated code. The root NOTICE is not a substitute for file-specific notices. For each derived source, record upstream commit and path, retain applicable notices and mark modifications prominently. Do not add blanket upstream copyright to independently written files without evidence.

Before distributing binaries, inventory linked components and include their applicable license texts and notices. This checklist is not a completed dependency or source-provenance audit.

## Rust dependencies

Run `cargo deny check licenses` after configuring an explicit approved license policy; use `cargo about generate` with an appropriate template to collect full dependency license texts. Review the resolved versions in Cargo.lock, target-specific dependencies and binary contents. Do not treat the current inventory as a complete notice bundle.
