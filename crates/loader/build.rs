#[path = "winres.rs"] mod winres;

fn main() {
   winres::embed(
      winres::Kind::Dll,
      "FourCord.dll",
      "4Cord runtime for Discord Phoenix",
      None,
      None,
   );
}
