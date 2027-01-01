# Fonts and colour profiles in the engine

The engine carries its fonts, character maps and colour profiles inside the program.
It reads no font or profile from the system and needs no outside files. The licence
of each item is in [THIRD-PARTY-LICENSES.md](../../THIRD-PARTY-LICENSES.md).

## Substitute fonts

A PDF file may use a font without embedding it. The engine then draws the text with a
substitute font of its own:

- **Liberation Sans, Serif and Mono** (Liberation Fonts 2.1.5, see
  [Fonts](../../THIRD-PARTY-LICENSES.md#fonts)) stand for the standard Latin faces:
  Helvetica and Arial, Times and Times New Roman, Courier and Courier New, each in
  regular, bold, italic and bold italic. A map in the program gives the face for each
  font name; a font that is not in the map gets a face by the flags of its font
  descriptor.
- **PDFE Symbol** and **PDFE Dingbats** (see
  [Fonts](../../THIRD-PARTY-LICENSES.md#fonts)) stand for `Symbol` and `ZapfDingbats`.
- **PDFE CJK Sans** (see [Fonts](../../THIRD-PARTY-LICENSES.md#fonts)) stands for CID
  fonts (Chinese, Japanese and Korean text) that the file does not embed.

The `info` report names the substitute file of each font that has one, in the field
`substitute`; for an embedded font the field is `null`.

## Character maps and glyph names

- The **Adobe CMap resources** (see [Data](../../THIRD-PARTY-LICENSES.md#data)) map the
  character codes of CID fonts to CIDs when a file names a predefined CMap without
  embedding it.
- The **Adobe Glyph List** (see [Data](../../THIRD-PARTY-LICENSES.md#data)) maps glyph
  names to Unicode; its second list, for the names of ZapfDingbats, gives the `/ToUnicode`
  of an embedded ZapfDingbats.

## Colour profiles

Three ICC profiles are built in (see [Data](../../THIRD-PARTY-LICENSES.md#data)):

| Profile | Default for | Switch that replaces it |
|---|---|---|
| sGrey | DeviceGray colour; the device profile of gray devices | `-sDefaultGrayProfile`, `-sOutputICCProfile` on gray devices |
| sRGB | DeviceRGB colour; the device profile of RGB devices | `-sDefaultRGBProfile`, `-sOutputICCProfile` on RGB devices |
| ISO Coated v2 (FOGRA39) | DeviceCMYK colour; the output (print) profile of CMYK devices | `-sDefaultCMYKProfile`, `-sOutputICCProfile`; without them the output intent of a PDF/X file |

The print proof ends in the profile of the device too: sRGB or sGrey, or the one of
`-sOutputICCProfile`. Its print profile is ISO Coated v2, and `-sDefaultCMYKProfile` replaces it.
The [help text](cli-help.txt) gives every profile switch with what it does on each device.
A file that claims PDF/X goes through the profile of its own output intent on the CMYK devices
and in the print proof ([Ghostscript compatibility](compatibility.md)); `-dUsePDFX3Profile` takes
the output intent of any file, and `-dUsePDFX3Profile=false` the built-in profile. So does `pdfwrite`
with `-sColorConversionStrategy=CMYK`, which also takes the output intent of a definition file. With
`=RGB` and `=Gray` the profile of the output intent is the source of the device colour of such a file,
and `-dBlackText` and `-dBlackVector` judge by it.

## Other data

The names of the ICC registry of characterized printing conditions (see
[Data](../../THIRD-PARTY-LICENSES.md#data)) are used by the PDF/X checks.
