# UI images

The root README uses 1080 × 760 PNG exports of the native iced/tiny-skia UI.
They come from the existing
`styled_pages_render_in_light_and_dark_without_a_window` rendering test in
`ui/src/dashboard/layout_tests.rs`. All machine names and status values are
synthetic test data; the test does not connect to a farm or open a window.

| README image | Renderer export |
| --- | --- |
| `machines-light.png` | `Machines-1080x760-light-orange.rgba` |
| `builds-light.png` | `Settings-Builds-1080x760-light-orange.rgba` |
| `appearance-dark.png` | `Settings-Appearance-1080x760-dark-orange.rgba` |

To regenerate on Windows, ensure this worktree's UI is stopped, create a
preview directory, and export through the isolated worktree test helper:

```powershell
$env:CRABFARM_UI_PREVIEW_DIR = Join-Path $env:TEMP 'crabfarm-ui-previews'
New-Item -ItemType Directory -Force -Path $env:CRABFARM_UI_PREVIEW_DIR
./scripts/ui-worktree.ps1 Test
```

The helper inherits the existing Cargo crabfarm wrapper configuration. Run
this Python snippet with Pillow installed, from the repository root and the
same session, to convert the exports above to PNG:

```python
import os
from pathlib import Path
from PIL import Image

source = Path(os.environ["CRABFARM_UI_PREVIEW_DIR"])
images = {
    "Machines-1080x760-light-orange.rgba": "machines-light.png",
    "Settings-Builds-1080x760-light-orange.rgba": "builds-light.png",
    "Settings-Appearance-1080x760-dark-orange.rgba": "appearance-dark.png",
}
for raw, png in images.items():
    image = Image.frombytes("RGBA", (1080, 760), (source / raw).read_bytes())
    image.convert("RGB").save(Path("assets/screenshots") / png, optimize=True)
```

Clear the process-local preview setting afterward:

```powershell
$env:CRABFARM_UI_PREVIEW_DIR = $null
```

Review the PNGs before committing them. Keep the original page framing and
colors; these exports show UI content without native window chrome.
