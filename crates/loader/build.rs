#[path = "winres.rs"] mod winres;

fn main() {
   winres::embed(
      winres::Kind::Dll,
      "FourCord.dll",
      "FourCord runtime for Discord Phoenix",
      None,
      None,
   );
}
