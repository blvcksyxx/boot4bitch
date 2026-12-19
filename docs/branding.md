# boot4bitch Brand Guidelines

boot4bitch is an open-source bootable USB creation application by **blvcksyxx**. The updated lockups retain the existing mark, palette, and geometric style.

## Concept

The symbol merges three ideas into one geometric mark:

- **USB drive:** a wide, landscape USB-A plug (cable stub on top, rectangular shell).
- **Forging:** the plug sits on a classic **anvil** silhouette (horn, plate, waist, base).
- **Bootable media:** two **electric-orange pins** run from the plug into the anvil, like hot metal at the strike point. This is where the drive becomes bootable.

Built from rectangles and one diagonal only: no gradients, no curves, no fine detail.

## Palette

| Role | Name | HEX |
|---|---|---|
| Base (light backgrounds) | Forge Black | `#0A0A0A` |
| Base (dark backgrounds) | Ash White | `#FAFAFA` |
| Accent | Electric Orange | `#FF5A00` |

Orange is used only for the pins and the wordmark's cursor block. Never use it for body text on white (low contrast).

## Wordmark

"boot4bitch" is custom monoline geometric lettering (16-unit stroke, butt caps, mitered joins), drawn as SVG paths, so it needs **no fonts** and renders identically everywhere. The orange block after the final "h" is a terminal cursor, a nod to the boot prompt. Always spell the project name `boot4bitch` in lowercase.

## Files

| File | Use |
|---|---|
| `logo.svg` | Horizontal lockup that **adapts automatically** to light/dark mode (README, website). |
| `logo-light.svg` | Lockup for **light** backgrounds (black mark). Use where CSS media queries are unsupported. |
| `logo-dark.svg` | Lockup for **dark** backgrounds (white mark). |
| `wordmark.svg` | Text-only wordmark, adaptive. |
| `icon-small.svg` | Compact black rounded tile with the original white and orange mark, no text. |
| `src-tauri/icons/icon.png` | 512×512 application icon raster. |
| `src-tauri/icons/icon.ico` | Windows application icon. |
| `src-tauri/icons/` | Platform-specific packaged icon sizes. |

GitHub README example (explicit dark/light switching):

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="logo-dark.svg">
  <img alt="boot4bitch" src="logo-light.svg" width="360">
</picture>
```

## Usage rules

- **Clear space:** keep at least the height of one orange pin's width ×4 (about 1/8 of the symbol height) free on all sides. Never place other elements within it.
- **Minimum size:** symbol alone 16 px; lockup 120 px wide; wordmark 96 px wide.
- **Backgrounds:** use `logo-light.svg` on light and `logo-dark.svg` on dark. Use `icon.svg` anywhere a tile is wanted.
- **Do not:** add gradients, shadows or outlines; recolor the orange; stretch or rotate the mark; put text inside the icon; typeset the name in another font.
- **One-color use:** if only one ink is available, render the whole mark in Forge Black or Ash White (set the orange to the same color).

## Typography for supporting material

The wordmark is not a typeface. For UI and docs use a neutral system or open-source sans (e.g. Inter, system-ui) and a monospace for code (e.g. JetBrains Mono).

## License

Brand assets are covered by the repository's MIT license.
