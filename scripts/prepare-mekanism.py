"""Stage an optional source integration. Never edit or run an installed native mod."""
import argparse
import hashlib
from pathlib import Path
import shutil

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("mekanism", type=Path, help="Mekanism: Horizon Edition v0.6.0 source")
parser.add_argument("destination", type=Path, help="New staging directory")
parser.add_argument("--tank-test", action="store_true",
                    help="Use the local AE2 SDK and include the native test instead of staging a release")
args = parser.parse_args()
source = args.mekanism.resolve()
out = args.destination.resolve()
if out.is_relative_to(source) or out.exists():
    parser.error("Choose a new directory outside the source")
expected = {
    "lib.rs": "bd8bb9f470f0f82880cb5dbcc02f6cc10d62d9744fbeff5c06de2748680c9006",
    "transfer.rs": "86de17626e0361eb39eb3bca59bf8a5b05b6fb9bfc4607c4042860fd205e57b8",
    "item_chemicals.rs": "081dfae6e3394a664314fcf348e960863fc26bb1fffb20ad982cd2ec0c465850",
}
files = {}
for name, digest in expected.items():
    text = (source / "src" / name).read_text(encoding="utf8")
    if hashlib.sha256(text.encode()).hexdigest() != digest:
        parser.error(f"Review changes to {name} before porting this adapter to another version")
    files[name] = text
if args.tank_test and not (source / "src/generated/blocks.json").is_file():
    parser.error("Use the full v0.6.0 source checkout for tests, including src/generated/blocks.json")
files["lib.rs"] += """
mod ae2_ports;
mod ae2_adapter;
"""
files["transfer.rs"] = files["transfer.rs"].replace(
    "    let ports = Arc::new(ports);",
    """    let ports = Arc::new(ports);
    let ae_ports = ports.clone();
    let ae_sides = sides.clone();
    r.block_entity_capability_offer(
        &crate::ae2_ports::RESOURCE_PORT,
        kind,
        always(move |at| Box::new(crate::ae2_adapter::Adapter(SavedChemicals {
            at, ports: ae_ports.clone(), sides: ae_sides.clone(), tube, live,
        })) as Box<dyn crate::ae2_ports::ResourcePort>),
    );""", 1)
files["item_chemicals.rs"] = files["item_chemicals.rs"].replace(
    "    r.item_capability(&ITEM_CHEMICAL,",
    """    r.item_capability(&crate::ae2_ports::ITEM_RESOURCE_PORT, id, |_, place: &ItemPlace| {
        Some(Box::new(crate::ae2_adapter::Adapter(OwnItem(place.clone(), Mutex::default())))
            as Box<dyn crate::ae2_ports::ResourcePort>)
    });
    r.item_capability(&ITEM_CHEMICAL,""", 1)
out.mkdir(parents=True)
for name in ("src", "assets", "data"):
    shutil.copytree(source / name, out / name)
for name in ("Cargo.toml", "Cargo.lock", "horizon-mod.toml", "LICENSE", "LICENSE-MEKANISM",
             "NOTICE", "README.md", "icon.png"):
    shutil.copyfile(source / name, out / name)
for name, text in files.items():
    (out / "src" / name).write_text(text, encoding="utf8", newline="\n")
shutil.copyfile(root / "src/api/ports.rs", out / "src/ae2_ports.rs")
shutil.copyfile(root / "examples/mekanism_adapter/ae2_adapter.rs.in", out / "src/ae2_adapter.rs")
if args.tank_test:
    test = (root / "examples/mekanism_adapter/tank_test.rs.in").read_text(encoding="utf8")
    with (out / "src/transfer.rs").open("a", encoding="utf8", newline="\n") as f:
        f.write(test)
    manifest = out / "Cargo.toml"
    sdk = (root / ".horizon/sdk/api/crates/horizon-mod-api").resolve(strict=True)
    before = 'horizon-mod-api = { path = ".horizon/sdk/api/crates/horizon-mod-api" }'
    after = 'horizon-mod-api = { features = ["testing"], path = "' + sdk.as_posix() + '" }'
    text = manifest.read_text(encoding="utf8")
    if text.count(before) != 1:
        parser.error("Unexpected SDK declaration in the test manifest")
    manifest.write_text(text.replace(before, after), encoding="utf8", newline="\n")
print(out)
