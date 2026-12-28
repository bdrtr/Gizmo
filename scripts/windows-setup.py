#!/usr/bin/env python3
"""A Windows setup program for a finished game: one .exe that somebody who is no programmer runs.

    scripts/windows-setup.py --name "Karayel" --version 1.2.0 --files dist/karayel --exe karayel.exe \\
        [--publisher NAME] [--icon game.ico] [--id karayel] --out karayel-setup.exe

It installs for whoever runs it, with no administrator's password, under their own programs; puts the
game in the Start menu and, if they leave the box ticked, on the desktop; is listed among Windows'
installed apps, and taken away from there. Installing a newer version takes the older away first. The
player's saves and settings (`SaveData`) are elsewhere and stay, both times. It speaks English and
Turkish, by Windows' language. `setup.exe /S` asks nothing (`/D=C:\\somewhere`, last, says where).

Made with NSIS: `makensis` when it is installed, else in a container (docker). Not signed: Windows warns
about a program it has not seen, until it is signed with a certificate (`signtool`), which is bought.
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path, PureWindowsPath

IMAGE = "gizmo-nsis"
DOCKERFILE = b"""FROM debian:12-slim
RUN apt-get update && apt-get install -y --no-install-recommends nsis && rm -rf /var/lib/apt/lists/*
"""


def quoted(text: str) -> str:
    """`text` inside an NSIS string."""
    if re.search(r"[\r\n]", text):
        sys.exit("windows-setup: a name with a line break in it")
    return '"' + text.replace("$", "$$").replace('"', '$\\"') + '"'


def windows(path: Path) -> str:
    return str(PureWindowsPath(*path.parts))


def in_folder(path: Path) -> str:
    """`path` under the folder it is installed in, as an NSIS string."""
    return '"$INSTDIR"' if path == Path(".") else '"$INSTDIR\\' + quoted(windows(path))[1:]


TEMPLATE = r"""Unicode true
@DEFINES@
!include "MUI2.nsh"
!include "LogicLib.nsh"
Name "${GAME_NAME}"
OutFile "made.exe"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\${GAME_FOLDER}"
InstallDirRegKey HKCU "${GAME_KEY}" "InstallLocation"
SetCompressor /SOLID lzma
ManifestDPIAware true
VIProductVersion "${GAME_NUMBERS}"
VIAddVersionKey "ProductName" "${GAME_NAME}"
VIAddVersionKey "FileDescription" "${GAME_NAME}"
VIAddVersionKey "ProductVersion" "${GAME_VERSION}"
VIAddVersionKey "FileVersion" "${GAME_VERSION}"
VIAddVersionKey "CompanyName" "${GAME_PUBLISHER}"
VIAddVersionKey "LegalCopyright" "${GAME_PUBLISHER}"
@ICON@
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${GAME_EXE}"
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Turkish"
LangString Running ${LANG_ENGLISH} "The game is open. Close it, then try again."
LangString Running ${LANG_TURKISH} "Oyun şu an açık. Kapatıp yeniden deneyin."
LangString Shortcut ${LANG_ENGLISH} "Shortcut on the desktop"
LangString Shortcut ${LANG_TURKISH} "Masaüstüne kısayol"
LangString Game ${LANG_ENGLISH} "The game"
LangString Game ${LANG_TURKISH} "Oyun"

; A program that is running cannot be written over: said before anything is touched, not half way.
!macro WAIT_CLOSED UN
Function ${UN}WaitClosed
  again:
  IfFileExists "$INSTDIR\${GAME_EXE}" 0 closed
  ClearErrors
  FileOpen $0 "$INSTDIR\${GAME_EXE}" a
  IfErrors open
  FileClose $0
  Goto closed
  open:
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(Running)" /SD IDCANCEL IDRETRY again
  SetErrorLevel 2
  Quit
  closed:
FunctionEnd
!macroend
!insertmacro WAIT_CLOSED ""
!insertmacro WAIT_CLOSED "un."

Section "$(Game)" Main
  SectionIn RO
  Call WaitClosed
  ; An older one here is taken away by its own list of files, which this version's may not have.
  ReadRegStr $1 HKCU "${GAME_KEY}" "InstallLocation"
  ${If} $1 == $INSTDIR
  ${AndIf} ${FileExists} "$INSTDIR\uninstall.exe"
    ExecWait '"$INSTDIR\uninstall.exe" /S _?=$INSTDIR'
  ${EndIf}
@PUT@
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${GAME_FOLDER}.lnk" "$INSTDIR\${GAME_EXE}"
  WriteRegStr HKCU "${GAME_KEY}" "DisplayName" "${GAME_NAME}"
  WriteRegStr HKCU "${GAME_KEY}" "DisplayVersion" "${GAME_VERSION}"
  WriteRegStr HKCU "${GAME_KEY}" "Publisher" "${GAME_PUBLISHER}"
  WriteRegStr HKCU "${GAME_KEY}" "DisplayIcon" "$INSTDIR\${GAME_EXE}"
  WriteRegStr HKCU "${GAME_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${GAME_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${GAME_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${GAME_KEY}" "EstimatedSize" @SIZE@
  WriteRegDWORD HKCU "${GAME_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${GAME_KEY}" "NoRepair" 1
SectionEnd

Section "$(Shortcut)" Desktop
  CreateShortcut "$DESKTOP\${GAME_FOLDER}.lnk" "$INSTDIR\${GAME_EXE}"
SectionEnd

Section "Uninstall"
  Call un.WaitClosed
@TAKE@
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${GAME_FOLDER}.lnk"
  Delete "$DESKTOP\${GAME_FOLDER}.lnk"
  DeleteRegKey HKCU "${GAME_KEY}"
SectionEnd
"""


def script(args, files: list[Path]) -> str:
    """The NSIS script. Every file is named, so that taking the game away takes the game's files and
    nothing else that is in the folder the player chose."""
    numbers = (re.findall(r"\d+", args.version) + ["0"] * 4)[:4]
    folders = sorted({p for f in files for p in f.parents if p != Path(".")}, key=lambda p: (len(p.parts), p))
    put = []
    for folder in [Path("."), *folders]:
        inside = [f for f in files if f.parent == folder]
        if inside:
            put.append(f"  SetOutPath {in_folder(folder)}")
            # (from a number: NSIS reads the name it packs a file from as a pattern, and by its own rules)
            put += [f'  File "/oname={quoted(f.name)[1:]} "files/{files.index(f)}"' for f in inside]
    put.append('  SetOutPath "$INSTDIR"')  # (the folder the shortcuts start the game in)
    take = [f"  Delete {in_folder(f)}" for f in files] + [f"  RMDir {in_folder(f)}" for f in reversed(folders)]
    defines = {
        "NAME": args.name,
        "EXE": windows(Path(args.exe)),
        "KEY": rf"Software\Microsoft\Windows\CurrentVersion\Uninstall\{args.id}",
        "FOLDER": args.folder,
        "PUBLISHER": args.publisher or args.name,
        "VERSION": args.version,
        "NUMBERS": ".".join(numbers),
    }
    icon = '!define MUI_ICON "game.ico"\n!define MUI_UNICON "game.ico"' if args.icon else ""
    parts = {
        "@DEFINES@": "\n".join(f"!define GAME_{k} {quoted(v)}" for k, v in defines.items()),
        "@ICON@": icon,
        "@PUT@": "\n".join(put),
        "@TAKE@": "\n".join(take),
        "@SIZE@": str(sum((args.files / f).stat().st_size for f in files) // 1024),
    }
    return re.sub("|".join(parts), lambda m: parts[m[0]], TEMPLATE)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--name", required=True, help="the game's name, as the player reads it")
    parser.add_argument("--version", required=True)
    parser.add_argument("--files", required=True, type=Path, help="the folder with everything the game needs")
    parser.add_argument("--exe", required=True, help="the game's program, in that folder")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--publisher")
    parser.add_argument("--icon", type=Path, help="an .ico for the setup program itself")
    parser.add_argument("--id", help="what Windows knows it by; never change it between versions (the name)")
    args = parser.parse_args()
    args.folder = re.sub(r'[<>:"/\\|?*]', "", args.name).strip(" .")
    args.id = args.id or args.folder
    if not args.folder or "\\" in args.id:
        parser.error("the name or the id cannot name a folder")
    files = sorted(p.relative_to(args.files) for p in args.files.rglob("*") if p.is_file())
    if Path(args.exe) not in files:
        parser.error(f"{args.exe} is not in {args.files}")

    with tempfile.TemporaryDirectory(prefix="gizmo-setup-") as temporary:
        work = Path(temporary)
        (work / "files").mkdir()
        for number, file in enumerate(files):
            shutil.copy(args.files / file, work / "files" / str(number))
        if args.icon:
            shutil.copy(args.icon, work / "game.ico")
        # (with its mark, so that every NSIS 3 reads it as UTF-8)
        (work / "setup.nsi").write_text(script(args, files), encoding="utf-8-sig")
        if shutil.which("makensis"):
            command = ["makensis", "-V2", "-WX", "setup.nsi"]
        elif shutil.which("docker"):
            subprocess.run(["docker", "build", "-q", "-t", IMAGE, "-"], input=DOCKERFILE, check=True,
                           stdout=subprocess.DEVNULL)
            user = ["-u", f"{os.getuid()}:{os.getgid()}"] if hasattr(os, "getuid") else []
            command = ["docker", "run", "--rm", "--network=none", *user, "-e", "HOME=/tmp", "-e", "LC_ALL=C.UTF-8",
                       "-v", f"{work}:/work", "-w", "/work", IMAGE, "makensis", "-V2", "-WX", "setup.nsi"]
        else:
            sys.exit("windows-setup: neither makensis (NSIS) nor docker is here")
        if subprocess.run(command, cwd=work).returncode != 0:
            sys.exit("windows-setup: NSIS did not make it")
        args.out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(work / "made.exe", args.out)
    print(f"{args.out} ({args.out.stat().st_size / 1e6:.1f} MB)")


if __name__ == "__main__":
    main()
