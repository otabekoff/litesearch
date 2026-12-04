# Security policy

Please report vulnerabilities privately, through
[GitHub's security advisories](https://github.com/otabekoff/litesearch/security/advisories/new),
not in public issues.

Relevant issues include anything that makes LiteSearch crash the WebAssembly
module, exhaust memory, or behave incorrectly on untrusted input (documents,
queries or serialized indexes). Serialized indexes are validated when loaded,
but treat indexes from untrusted sources with the same care as any input.

Only the latest release receives fixes.
