"""Build native distribution packages from a tested release binary."""
import argparse, hashlib, os, pathlib, plistlib, shutil, struct, subprocess, tempfile
P = pathlib.Path
ROOT = P(__file__).resolve().parents[1]
def run(*args, **kw):
    subprocess.run([str(a) for a in args], check=True, **kw)
def copy(src,dst,mode=None):
    dst.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(src,dst)
    if mode is not None: dst.chmod(mode)
def mac(binary, out, arch, version, tmp):
    stage=tmp/"dmg"; app=stage/"LanSprig.app"; contents=app/"Contents"
    copy(binary,contents/"MacOS/lansprig",0o755)
    copy(ROOT/"packaging/macos/launcher",contents/"MacOS/launcher",0o755)
    copy(ROOT/"LICENSE",contents/"Resources/LICENSE.txt")
    png=(ROOT/"assets/lansprig.png").read_bytes()
    icon=struct.pack(">4sI",b"icns",len(png)+16)+struct.pack(">4sI",b"ic08",len(png)+8)+png
    (contents/"Resources/LanSprig.icns").write_bytes(icon)
    with (contents/"Info.plist").open("wb") as f:
        plistlib.dump({"CFBundleName":"LanSprig","CFBundleDisplayName":"LanSprig",
          "CFBundleIdentifier":"io.github.abdul-karim-mia.lansprig",
          "CFBundleExecutable":"launcher","CFBundleIconFile":"LanSprig.icns",
          "CFBundlePackageType":"APPL","CFBundleShortVersionString":version,
          "CFBundleVersion":version,"NSHighResolutionCapable":True,"LSUIElement":True},f)
    run("plutil","-lint",contents/"Info.plist")
    # Ad-hoc signing is not Developer ID signing or notarization.
    run("codesign","--force","--sign","-",contents/"MacOS/lansprig")
    run("codesign","--force","--sign","-",app)
    run("codesign","--verify","--deep","--strict",app)
    (stage/"Applications").symlink_to("/Applications")
    run("hdiutil","create","-volname","LanSprig","-srcfolder",stage,"-format","UDZO","-ov",out/f"lansprig-macos-{arch}.dmg")
def linux(binary,out,arch,version,tmp):
    tree=tmp/"tree"; debarch={"x64":"amd64","arm64":"arm64"}[arch]
    rpmarch={"x64":"x86_64","arm64":"aarch64"}[arch]
    copy(binary,tree/"usr/bin/lansprig",0o755)
    copy(ROOT/"packaging/linux/launcher",tree/"usr/bin/lansprig-launcher",0o755)
    copy(ROOT/"packaging/linux/lansprig.desktop",tree/"usr/share/applications/lansprig.desktop")
    copy(ROOT/"assets/lansprig.png",tree/"usr/share/icons/hicolor/256x256/apps/lansprig.png")
    copy(ROOT/"LICENSE",tree/"usr/share/doc/lansprig/copyright")
    deb=tmp/"deb"; shutil.copytree(tree,deb); (deb/"DEBIAN").mkdir()
    # Let dpkg-shlibdeps derive the executable's actual dynamic-library dependencies.
    depdir=tmp/"deps"; (depdir/"debian").mkdir(parents=True)
    (depdir/"debian/control").write_text("Source: lansprig\nSection: net\nPriority: optional\nMaintainer: Abdul Karim Mia\n\nPackage: lansprig\nArchitecture: any\nDescription: Temporary file sharing\n")
    deps=subprocess.check_output(["dpkg-shlibdeps","-O",str(binary)],cwd=depdir,text=True).strip().removeprefix("shlibs:Depends=")
    (deb/"DEBIAN/control").write_text(f"Package: lansprig\nVersion: {version}\nSection: net\nPriority: optional\nArchitecture: {debarch}\nMaintainer: Abdul Karim Mia\nDepends: {deps}, zenity\nHomepage: https://github.com/abdul-karim-mia/LanSprig\nDescription: Lightweight temporary file and folder sharing\n")
    run("dpkg-deb","--root-owner-group","--build",deb,out/f"lansprig-linux-{arch}.deb")
    run("dpkg-deb","--info",out/f"lansprig-linux-{arch}.deb")
    top=tmp/"rpm"; top.mkdir()
    spec=tmp/"lansprig.spec"
    spec.write_text(f"""%global debug_package %{{nil}}
%global _build_id_links none
Name: lansprig
Version: {version}
Release: 1
Summary: Lightweight temporary file and folder sharing
License: MIT
URL: https://github.com/abdul-karim-mia/LanSprig
Requires: zenity
%description
Temporary local and remote file sharing.
%install
mkdir -p %{{buildroot}}
cp -a "{tree}/." "%{{buildroot}}/"
%files
/usr/bin/lansprig
/usr/bin/lansprig-launcher
/usr/share/applications/lansprig.desktop
/usr/share/icons/hicolor/256x256/apps/lansprig.png
/usr/share/doc/lansprig/copyright
""")
    run("rpmbuild","-bb","--define",f"_topdir {top}","--target",rpmarch,spec)
    copy(next((top/"RPMS").rglob("lansprig-*.rpm")),out/f"lansprig-linux-{arch}.rpm")
    # AppImage: pin upstream tool bytes; refuse changed downloads.
    import urllib.request
    tool=tmp/"appimagetool"
    digest={"x64":"e8c1169c4af66c3184d7ee110713d4be04befe671fa358e2c1591ee840553b03","arm64":"d6a061996de690434996c2a523eafedd0a23780aaf02d69ce364537e71607e94"}[arch]
    urllib.request.urlretrieve(f"https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-{rpmarch}.AppImage",tool)
    if hashlib.sha256(tool.read_bytes()).hexdigest()!=digest: raise RuntimeError("AppImage tool changed; review and update pinned checksum")
    tool.chmod(0o755)
    appdir=tmp/"LanSprig.AppDir"; shutil.copytree(tree,appdir)
    copy(ROOT/"packaging/linux/AppRun",appdir/"AppRun",0o755)
    copy(ROOT/"packaging/linux/lansprig.desktop",appdir/"lansprig.desktop")
    copy(ROOT/"assets/lansprig.png",appdir/"lansprig.png")
    run(tool,appdir,out/f"lansprig-linux-{arch}.AppImage",env={**os.environ,"ARCH":rpmarch,"APPIMAGE_EXTRACT_AND_RUN":"1"})
def main():
    p=argparse.ArgumentParser();p.add_argument("platform",choices=["macos","linux"]);p.add_argument("arch",choices=["x64","arm64"]);p.add_argument("binary",type=P);p.add_argument("out",type=P);p.add_argument("version");a=p.parse_args()
    a.out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="lansprig-pack-") as tmp:
        (mac if a.platform=="macos" else linux)(a.binary.resolve(),a.out.resolve(),a.arch,a.version,P(tmp))
if __name__=="__main__":main()
