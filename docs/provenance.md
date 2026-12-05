# Provenance

ReLIVE Backstage is a clean-room implementation, written in 2026.

1. The design notes in `docs/design/` were written first, from public sources only: the RBJ Audio
   EQ Cookbook, Julius O. Smith III's CCRMA books, Schroeder (1962), Moorer (1979), Freeverb
   (public domain), the W3C Web Audio API formulas, and others. Each rule cites its sources, and
   `docs/design/sources.md` lists them all.
2. The Rust code in `src/` was then written from those notes alone.
3. Neither step used the source code, documentation or internals of any other audio framework or
   product.

Every link in `docs/design/sources.md` was checked against the published source in December 2026.
