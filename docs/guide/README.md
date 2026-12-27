# ifPDF Engine guide

- [What the engine does](features.md): features area by area, where each one is
  available, and how the engine answers where a feature is not there yet.
- [Ghostscript compatibility](compatibility.md): what is checked against Ghostscript,
  where the engine differs by the standard or by decision, and CPU requirements.
- [Output files and determinism](output.md): what each output device writes, file
  names, BigTIFF, profiles in files, and when the output is the same bytes.
- [Command line](cli.md): the two ways in, examples, how switches are treated, exit
  codes and messages.
- [Command-line help](cli-help.txt): the full text of `ifpdf -h`, generated
  from the code.
- [Diagnostic codes](codes.md): every error and warning code with when it is raised
  and what to do.
- [The `info` schema](info-schema.json): the JSON Schema 2020-12 of the output of
  `info`, generated from the code.
- [Objects left out](omitted.md): the record of every object a drawn page leaves out,
  its reasons, its limit and what stays the same across options; its
  [schema](omitted-schema.json) for `-sifPDFOmitted`.
- [Objects drawn with a repair](repaired.md): the record of every object a page draws although
  something the file gives for it was skipped or replaced, its reasons and its limit.
- [Objects noted](noted.md): the record of every object concerned by two warnings that skip and
  replace nothing, its reasons and how to join it to the warning.
- [Limits and protection](limits.md): what each operation may count, decode and hold,
  the default of every limit, and what happens when one is hit.
- [Using the engine as a library](embedding.md): depending on the crates, the entry
  function of each task, and examples.
- [Fonts and colour profiles in the engine](resources.md): the substitute fonts,
  character maps and ICC profiles built into the program, and the switches that
  replace the profiles.

Ghostscript is a trademark of Artifex Software, Inc.; ifPDF Engine is not affiliated with Artifex.
