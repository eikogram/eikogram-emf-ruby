# frozen_string_literal: true

require "spec_helper"
require "yaml"

RSpec.describe "emf-rs lineage manifest" do
  let(:root) { File.expand_path("../../..", __dir__) }
  let(:manifest_path) { File.join(root, "emf-rs", "LINEAGE.yml") }
  let(:manifest) { YAML.safe_load_file(manifest_path) }
  let(:cargo) { File.read(File.join(root, "emf-rs", "Cargo.toml")) }
  let(:members) do
    cargo[/^\[workspace\].*?^members\s*=\s*\[(.*?)\]/m, 1].scan(%r{"crates/([^"]+)"}).flatten
  end

  it "exists and parses" do
    expect(File).to exist(manifest_path)
    expect(manifest).to be_a(Hash)
    expect(manifest.dig("upstream", "repo")).to eq("eikogram/eikogram-emf")
  end

  let(:follow_up_path) { "TODO.plan/10-progress.md" }

  it "links all three lineage documents to the vendored workspace follow-up" do
    target = "#{follow_up_path}#retire-the-vendored-emf-rs-workspace"
    links = {
      "README.adoc" => "link:#{target}[",
      "emf-rs/README.md" => "](../#{target})",
      "emf-rs/LINEAGE.yml" => "https://github.com/eikogram/eikogram-emf-ruby/blob/main/#{target}"
    }
    links.each do |path, link|
      text = File.read(File.join(root, path))
      expect(text).to include(link), "Missing retirement checklist link in #{path}"
      expect(text).not_to match(%r{#105\b|/issues/105\b}), "Stale retirement reference in #{path}"
    end
  end

  it "tracks both lane migrations and workspace removal before closing the issue" do
    progress = File.read(File.join(root, follow_up_path))
    follow_up = progress[/^## Retire the vendored emf-rs workspace\n(.*?)(?=^## |\z)/m, 1]
    expect(follow_up).not_to be_nil
    expect(follow_up).to include("https://github.com/eikogram/eikogram-emf-ruby/issues/105")
    %w[snapshot magnus].each do |lane|
      expect(follow_up).to match(/^- \[.\] .*`#{lane}`.*released upstream artifacts.*emf_abi_version/)
    end
    expect(follow_up).to include("Remove the vendored `emf-rs/` workspace")
  end

  def settled_sync_direction?(direction, crates)
    return false unless %w[vendored-is-source upstream-mirror interim-pin-until-abi-compatible-release].include?(direction)
    return true unless direction == "upstream-mirror"

    crates.values.all? { |crate| crate["origin"] == "mirrored" }
  end

  it "accepts both non-mirror directions for vendored crates" do
    crates = { "engine" => { "origin" => "vendored-only" } }
    expect(settled_sync_direction?("vendored-is-source", crates)).to be(true)
    expect(settled_sync_direction?("interim-pin-until-abi-compatible-release", crates)).to be(true)
  end

  [nil, "", "undecided", "undecided: interim pin", "unknown", "interim-pin-until-engines-1.0"].each do |direction|
    it "rejects #{direction.inspect} as a sync direction" do
      expect(settled_sync_direction?(direction, manifest["crates"])).to be(false)
    end
  end

  it "requires every crate to be mirrored for upstream-mirror" do
    crates = { "engine" => { "origin" => "mirrored" } }
    expect(settled_sync_direction?("upstream-mirror", crates)).to be(true)
    crates["ffi"] = { "origin" => "vendored-only" }
    expect(settled_sync_direction?("upstream-mirror", crates)).to be(false)
  end

  it "requires a settled sync direction consistent with the manifest's crate origins" do
    direction = manifest.fetch("sync_direction")
    expect(direction).not_to match(/undecided/i)
    message = "Invalid sync_direction #{direction.inspect} for the declared crate origins"
    expect(settled_sync_direction?(direction, manifest["crates"])).to be(true), message
  end

  it "cites the c3 divergence report in the sync direction rationale" do
    rationale = File.read(manifest_path)[/^# (.+)\nsync_direction:/, 1]
    expect(rationale).to match(/\b(?:c3|1782-03|mycroft)\b/i)
  end

  it "classifies every workspace member and nothing else" do
    expect(members).not_to be_empty
    classified = manifest["crates"].keys
    expect(members - classified).to eq([])
    expect(classified - members).to eq([])
    manifest["crates"].each_value do |crate|
      expect(%w[vendored-only mirrored]).to include(crate["origin"])
      expect(crate["abi"]).to be_a(String)
    end
  end

  it "takes the record-abi pin from the manifest, not from a literal in rust.yml" do
    workflow = File.read(File.join(root, ".github", "workflows", "rust.yml"))
    expect(manifest.dig("upstream", "record_abi_revision")).to match(/\A[0-9a-f]{40}\z/)
    expect(workflow).not_to match(/\b[0-9a-f]{40}\b/)
    expect(workflow).to include("emf-rs/LINEAGE.yml", "record_abi_revision")
    expect(workflow).to match(/echo "EMF_RS_REVISION=.*" >> "\$GITHUB_ENV"/)
    expect(workflow).to include("ref: ${{ env.EMF_RS_REVISION }}")
  end

  it "matches the vendored eikogram-emf-ffi header exports" do
    header = File.read(File.join(root, "emf-rs", "crates", "eikogram-emf-ffi", "include", "emf.h"))
    ffi = manifest.dig("crates", "eikogram-emf-ffi")
    ffi["exports"].each { |sym| expect(header).to match(/\b#{sym}\s*\(/) }
    ffi["not_exported"].each { |sym| expect(header).not_to match(/\b#{sym}\b/) }
  end

  describe "README.adoc" do
    let(:readme) { File.read(File.join(root, "README.adoc")) }

    it "mentions emf-rs/LINEAGE.yml" do
      expect(readme).to include("emf-rs/LINEAGE.yml")
    end

    it "gives every paragraph naming a native ABI one of the two lineage labels" do
      labels = ["vendored `emf-rs/`", "eikogram/eikogram-emf"]
      paragraphs = readme.split(/\n\s*\n/).grep(/\b(snapshot|record) ABI\b/i)
      expect(paragraphs).not_to be_empty
      expect(paragraphs.reject { |para| labels.any? { |l| para.include?(l) } }).to eq([])
    end
  end

  describe "native lanes" do
    let(:lanes) { manifest["lanes"] }
    let(:ext_dir) { File.join(root, "ext", "emf_native") }
    let(:ext_cargo) { File.read(File.join(ext_dir, "Cargo.toml")) }
    let(:path_deps) { cargo_path_dependencies(ext_cargo).map { |path| File.expand_path(path, ext_dir) } }

    # Every `path = "..."` in any dependency table: [dependencies],
    # [dev-dependencies], [build-dependencies], [target.<cfg>.dependencies]
    # and the table form [dependencies.foo].
    def cargo_path_dependencies(text)
      dep_section = /(\A|\.)(dev-|build-)?dependencies(\.[^.\s]+)?\z/
      section = nil
      text.each_line.flat_map do |line|
        line = line.sub(/\s#.*/, "")
        if (header = line[/\A\s*\[+([^\]]+)\]+/, 1])
          section = header.strip
          []
        elsif section&.match?(dep_section)
          line.scan(/(?:\A|[{,.\s])path\s*=\s*"([^"]+)"/).flatten
        else
          []
        end
      end
    end

    describe "cargo path dependency scan" do
      it "sees the table form [dependencies.foo]" do
        text = "[dependencies.foo]\npath = \"../../emf-rs/crates/foo\"\n"
        expect(cargo_path_dependencies(text)).to eq(["../../emf-rs/crates/foo"])
      end

      it "sees build-, dev- and target-specific dependency tables" do
        text = <<~TOML
          [build-dependencies]
          a = { path = "../a" }
          [dev-dependencies]
          b = { path = "../b" }
          [target.'cfg(unix)'.dependencies]
          c = { path = "../c" }
          [target.'cfg(unix)'.dependencies.d]
          path = "../d"
        TOML
        expect(cargo_path_dependencies(text)).to eq(%w[../a ../b ../c ../d])
      end

      it "ignores paths outside dependency tables" do
        text = "[lib]\npath = \"src/lib.rs\"\n[dependencies]\nx = \"1\"\n"
        expect(cargo_path_dependencies(text)).to eq([])
      end
    end

    it "names the snapshot, magnus and record_abi lanes" do
      expect(lanes).to be_a(Hash)
      expect(lanes.keys).to match_array(%w[snapshot magnus record_abi])
      lanes.each_value { |lane| expect(lane["abi"]).to be_a(String).and(satisfy { |s| !s.empty? }) }
    end

    it "binds every lane to a classified crate or the upstream pin" do
      lanes.each do |name, lane|
        if lane.key?("crate")
          expect(manifest["crates"]).to have_key(lane["crate"]), "lane #{name}: unknown crate #{lane['crate']}"
        else
          expect(lane["upstream"]).to eq("record_abi_revision")
          expect(manifest.dig("upstream", "record_abi_revision")).to match(/\A[0-9a-f]{40}\z/)
        end
      end
    end

    it "resolves every ext/emf_native path dependency to a classified crate listed under the magnus lane" do
      expect(path_deps).not_to be_empty
      crates_dir = File.join(root, "emf-rs", "crates") + File::SEPARATOR
      names = path_deps.map do |dir|
        expect(dir).to start_with(crates_dir), "path dependency #{dir} is outside emf-rs/crates"
        dir.delete_prefix(crates_dir)
      end
      expect(names - manifest["crates"].keys).to eq([])
      expect(lanes.dig("magnus", "path_dependencies")).to match_array(names)
    end

    it "gives each crate-bound lane the ABI and markers its crate exports" do
      lanes.each_value do |lane|
        next unless lane["crate"]

        expect(manifest.dig("crates", lane["crate"], "abi")).to eq(lane["abi"])
        expect(lane["markers"]).to eq(manifest.dig("crates", lane["crate"], "exports"))
      end
    end

    it "keeps the record_abi markers equal to the README ABI table markers" do
      readme = File.read(File.join(root, "README.adoc"))
      row = readme[/^\|Record ABI\s*\n\|(.*)$/, 1]
      expect(row).not_to be_nil
      expect(lanes.dig("record_abi", "markers")).to eq(row.scan(/`([^`]+)`/).flatten)
      expect(lanes.dig("record_abi", "markers")).to eq(%w[emf_rs_version emf_record_payload])
    end

    let(:readme) { File.read(File.join(root, "README.adoc")) }
    let(:lineage_section) { readme[/^==== Native lineage\n(.*?)(?=^==+ |\z)/m, 1] }

    it "documents every lane and its lineage in the README Native lineage section" do
      expect(readme).to include("emf-rs/LINEAGE.yml")
      intro = readme[/\A.*?\n\n(.*?)\n\n/m, 1]
      status_bullet = readme[/^\* \*\*Native backend\*\*:.*?(?=^\* |^$)/m]
      [intro, status_bullet].each do |claim|
        expect(claim).to include("<<Native lineage>>")
      end
      section = lineage_section
      expect(section).not_to be_nil
      expect(section).to include("emf-rs/LINEAGE.yml")
      lanes.each do |name, lane|
        row = section.lines.find { |line| line.start_with?("|`#{name}`") }
        expect(row).not_to be_nil, "README Native lineage has no row for lane #{name}"
        index = section.lines.index(row)
        cells = section.lines[index, 3].join
        expect(cells).to include(lane["abi"])
        if lane["crate"]
          expect(cells).to include(lane["crate"])
        else
          expect(cells).to include(lane["upstream"])
        end
      end
    end

    it "states the settled manifest direction in the README Native lineage section" do
      expect(lineage_section).not_to include("undecided")
      expect(lineage_section).to include(manifest["sync_direction"])
    end

    it "requires released artifacts to provide the vendored lanes' snapshot ABI in both documents" do
      vendored_lanes = %w[snapshot magnus]
      [lineage_section, File.read(manifest_path)].each do |text|
        condition = text.gsub(/^# /, "")[/^Switch [^.]+\./]
        expect(condition).to include("released", "only when", "snapshot ABI")
        vendored_lanes.each do |name|
          expect(condition).to include("`#{name}`", *lanes.fetch(name).fetch("markers"))
        end
      end
    end
  end
end
