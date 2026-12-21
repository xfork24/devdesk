"""Copies native command-line tools, and every shared library they load, into the bundle.

The PDF operations run poppler's command-line tools, and inspecting an image runs Tesseract.
Inside the sandbox the extension can read only its own files and the operating system's, so a
tool installed on the build machine (for example under /opt/homebrew) is out of reach at run
time. This module copies the tools and the closure of libraries they load (everything beyond the
operating system's own) into `native/bin` and `native/lib`, and Tesseract's language data into
`native/share/tessdata`, so the bundle carries them.

macOS: load commands are rewritten to `@loader_path`, rpaths are dropped, and each file is
signed again ad hoc, since editing a Mach-O invalidates its signature. If a result still names
a library outside the bundle or the system, the build stops.
Linux: the libraries are copied next to each other and the adapter sets `LD_LIBRARY_PATH`; the C
library and the dynamic loader stay the system's.
"""

import re
import shutil
import subprocess
import sys
from collections import deque
from pathlib import Path

POPPLER = ("pdfinfo", "pdftotext", "pdftoppm", "pdfunite")
TESSERACT = ("tesseract",)
# The runner reads with `chi_sim+eng` when Chinese is installed and with `eng` otherwise.
TESSDATA_REQUIRED = ("eng",)
TESSDATA_OPTIONAL = ("chi_sim",)
TESSDATA_DIR = re.compile(r'List of available languages in "(.+?)"')
MACOS_SYSTEM = ("/usr/lib/", "/System/")
# The C library and the loader belong to the system on Linux; copying them breaks the process.
LINUX_SYSTEM = (
    "linux-vdso", "ld-linux", "libc.so", "libm.so", "libpthread.so", "libdl.so", "librt.so",
    "libresolv.so",
)
# Homebrew kegs keep COPYING/LICENSE files; Debian keeps one `copyright` file per package.
LICENSE_FILES = re.compile(r"^(COPYING|LICENSE|LICENCE|NOTICE|copyright$)", re.IGNORECASE)
RPATH = re.compile(r"cmd LC_RPATH\n\s+cmdsize \d+\n\s+path (.+?) \(offset")


def run(*command: str) -> str:
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout


def locate(tools: tuple[str, ...], search: Path | None, hint: str) -> dict[str, Path]:
    """Each tool's real file, from `search` or else from PATH."""
    found = {}
    for tool in tools:
        candidate = search / tool if search else shutil.which(tool)
        if not candidate or not Path(candidate).is_file():
            sys.exit(f"cannot find {tool} in {search or 'PATH'}: {hint}")
        found[tool] = Path(candidate).resolve()
    return found


def tessdata(tesseract: Path, search: Path | None) -> dict[str, Path]:
    """The language files to pack: `eng` must exist, `chi_sim` is taken when present. They come
    from `search`, or else from the directory `tesseract` itself reads."""
    if search is None:
        listing = subprocess.run([str(tesseract), "--list-langs"], capture_output=True,
                                 text=True, check=True)
        match = TESSDATA_DIR.search(listing.stdout + listing.stderr)
        if not match:
            sys.exit("tesseract did not say where its language data is: pass --tessdata")
        search = Path(match[1])
    found = {}
    for language in (*TESSDATA_REQUIRED, *TESSDATA_OPTIONAL):
        path = search / f"{language}.traineddata"
        if path.is_file():
            found[path.name] = path.resolve()
        elif language in TESSDATA_REQUIRED:
            sys.exit(f"{path} is missing: install Tesseract's {language} data or pass --tessdata")
        else:
            print(f"note: {path} is missing; OCR in the bundle reads English only", file=sys.stderr)
    return found


def bundle(tools: dict[str, Path], languages: dict[str, Path], root: Path) -> None:
    """Copies `tools` and their libraries into `root/bin` and `root/lib`, and Tesseract's
    `languages` into `root/share/tessdata` (the adapter points TESSDATA_PREFIX there)."""
    if sys.platform == "darwin":
        libraries = _macos_closure(tools.values())
    elif sys.platform.startswith("linux"):
        libraries = _linux_closure(tools.values())
    else:
        sys.exit(f"bundling native tools is not supported on {sys.platform}")
    (root / "bin").mkdir(parents=True)
    (root / "lib").mkdir()
    for name, source in tools.items():
        shutil.copyfile(source, root / "bin" / name)
        (root / "bin" / name).chmod(0o755)
    for leaf, source in libraries.items():
        shutil.copyfile(source, root / "lib" / leaf)
        (root / "lib" / leaf).chmod(0o644)
    (root / "share/tessdata").mkdir(parents=True)
    for name, source in languages.items():
        shutil.copyfile(source, root / "share/tessdata" / name)
    if sys.platform == "darwin":
        _macos_relink(root, libraries)
    _licenses(root, [*tools.values(), *libraries.values(), *languages.values()])


def _add(libraries: dict[str, Path], leaf: str, path: Path) -> bool:
    """Records a library under the name it is loaded by; two different files with one name stop
    the build."""
    known = libraries.get(leaf)
    if known is None:
        libraries[leaf] = path
        return True
    if known != path:
        sys.exit(f"two libraries named {path.name}: {known} and {path}")
    return False


# ---- macOS ----


def _macos_references(path: Path) -> list[str]:
    """The libraries a Mach-O file loads, without its own install name."""
    own = run("otool", "-D", str(path)).splitlines()[1:]
    lines = run("otool", "-L", str(path)).splitlines()[1:]
    names = [line.strip().split(" (compatibility")[0] for line in lines if line.strip()]
    return [name for name in names if name not in own]


def _macos_rpaths(path: Path) -> list[str]:
    return RPATH.findall(run("otool", "-l", str(path)))


def _macos_resolve(reference: str, loader: Path) -> Path | None:
    """The file `reference` names when `loader` loads it; None for a system library."""
    if reference.startswith(MACOS_SYSTEM):
        return None
    if reference.startswith("@rpath/"):
        leaf = reference.removeprefix("@rpath/")
        for rpath in _macos_rpaths(loader):
            base = Path(rpath.replace("@loader_path", str(loader.parent))
                        .replace("@executable_path", str(loader.parent)))
            if (base / leaf).is_file():
                return (base / leaf).resolve()
        sys.exit(f"{loader} loads {reference}, which none of its rpaths provides")
    if reference.startswith(("@loader_path/", "@executable_path/")):
        return (loader.parent / reference.split("/", 1)[1]).resolve()
    if reference.startswith("/") and Path(reference).is_file():
        return Path(reference).resolve()
    sys.exit(f"{loader} loads {reference}, which does not exist on this machine")


def _macos_closure(tools) -> dict[str, Path]:
    libraries: dict[str, Path] = {}
    queue = deque(tools)
    while queue:
        loader = queue.popleft()
        for reference in _macos_references(loader):
            target = _macos_resolve(reference, loader)
            leaf = reference.rsplit("/", 1)[-1]
            if target is not None and _add(libraries, leaf, target):
                queue.append(target)
    return libraries


def _macos_relink(root: Path, libraries: dict[str, Path]) -> None:
    files = [*sorted((root / "bin").iterdir()), *sorted((root / "lib").iterdir())]
    for path in files:
        is_library = path.parent.name == "lib"
        prefix = "@loader_path/" if is_library else "@loader_path/../lib/"
        command = ["install_name_tool"]
        if is_library:
            command += ["-id", f"@loader_path/{path.name}"]
        for reference in _macos_references(path):
            leaf = reference.rsplit("/", 1)[-1]
            if not reference.startswith(MACOS_SYSTEM) and leaf in libraries:
                command += ["-change", reference, prefix + leaf]
        for rpath in _macos_rpaths(path):
            command += ["-delete_rpath", rpath]
        path.chmod(0o644 if is_library else 0o755)
        subprocess.run([*command, str(path)], check=True, capture_output=True)
        subprocess.run(["codesign", "--force", "--sign", "-", str(path)],
                       check=True, capture_output=True)
    for path in files:
        for reference in _macos_references(path):
            inside = (reference.startswith("@loader_path/")
                      and (path.parent / reference.split("/", 1)[1]).is_file())
            if not (inside or reference.startswith(MACOS_SYSTEM)):
                sys.exit(f"{path.name} still loads {reference} from outside the bundle")
        if _macos_rpaths(path):
            sys.exit(f"{path.name} still has an rpath")


# ---- Linux ----


def _linux_closure(tools) -> dict[str, Path]:
    libraries: dict[str, Path] = {}
    for tool in tools:
        for line in run("ldd", str(tool)).splitlines():
            if "not found" in line:
                sys.exit(f"{tool} loads a library this machine does not have: {line.strip()}")
            match = re.match(r"\s*(\S+) => (/\S+) \(", line)
            if match and not match[1].startswith(LINUX_SYSTEM):
                # The soname the loader asks for, with the bytes of the file it resolves to.
                _add(libraries, match[1], Path(match[2]).resolve())
    return libraries


# ---- licences ----


def _licenses(root: Path, sources: list[Path]) -> None:
    """Each component's licence files where the package manager keeps them, and a list of what
    was copied from where. Poppler is GPL: these files travel with every bundle."""
    target = root / "licenses"
    target.mkdir()
    lines = []
    for source in sources:
        package = _package_of(source)
        lines.append(f"{source.name}\t{package[0] if package else '-'}\t{source}")
        if package and package[1].is_dir() and not (target / package[0]).exists():
            found = [p for p in package[1].iterdir() if p.is_file() and LICENSE_FILES.match(p.name)]
            if found:
                (target / package[0]).mkdir()
                for item in found:
                    shutil.copyfile(item, target / package[0] / item.name)
    (target / "MANIFEST.txt").write_text("\n".join(sorted(lines)) + "\n")


def _package_of(source: Path) -> tuple[str, Path] | None:
    """`(name-version, directory with its licence files)`, for Homebrew or dpkg packages."""
    parts = source.parts
    if "Cellar" in parts:
        at = parts.index("Cellar")
        return f"{parts[at + 1]}-{parts[at + 2]}", Path(*parts[: at + 3])
    if shutil.which("dpkg"):
        # With merged /usr, dpkg may record /lib/... for a file that resolves to /usr/lib/...
        candidates = [str(source)]
        if source.parts[1:2] == ("usr",):
            candidates.append(str(Path("/", *source.parts[2:])))
        for candidate in candidates:
            owner = subprocess.run(["dpkg", "-S", candidate], capture_output=True, text=True)
            if owner.returncode == 0:
                name = owner.stdout.split(":", 1)[0]
                return name, Path("/usr/share/doc") / name
    return None
