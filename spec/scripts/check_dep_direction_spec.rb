# frozen_string_literal: true

require "json"
require "open3"
require "spec_helper"
require "tmpdir"

RSpec.describe "script/check_dep_direction" do
  let(:root) { File.expand_path("../..", __dir__) }
  let(:script) { File.join(root, "script", "check_dep_direction") }

  def run_script(*arguments)
    Open3.capture2e(RbConfig.ruby, script, *arguments, chdir: root)
  end

  def metadata_with(edges, extra_members: [])
    members = %w[eikogram-emf eikogram-emf-ffi] + extra_members
    dependencies = Hash.new { |hash, crate| hash[crate] = [] }
    edges.each do |from, to, kind|
      dependencies[from] << { "name" => to, "kind" => kind == "normal" ? nil : kind, "path" => "/#{to}", "optional" => false }
    end
    {
      "workspace_members" => members,
      "packages" => members.map do |crate|
        { "id" => crate, "name" => crate, "manifest_path" => "/#{crate}/Cargo.toml", "dependencies" => dependencies[crate] }
      end
    }
  end

  def run_on(metadata)
    Dir.mktmpdir do |dir|
      path = File.join(dir, "metadata.json")
      File.write(path, JSON.generate(metadata))
      run_script("--metadata-file", path)
    end
  end

  it "passes its own negative self-tests" do
    output, status = run_script("--self-test")
    expect(status).to be_success
    expect(output).to include("self-test: all cases pass")
  end

  it "allows the EMF model to project through the eikogram super-model" do
    metadata = metadata_with([%w[eikogram-emf eikogram normal]], extra_members: ["eikogram"])
    output, status = run_on(metadata)
    expect(status).to be_success, output
    expect(output).to include("workspace edge(s) checked - OK")
  end

  it "rejects the EMF model depending on the raster super-model instead" do
    metadata = metadata_with([%w[eikogram-emf eikopixel normal]], extra_members: ["eikopixel"])
    output, status = run_on(metadata)
    expect(status).not_to be_success
    expect(output).to include("ILLEGAL EDGE: eikogram-emf --(normal)--> eikopixel")
  end

  it "fails when a binding depends on a crate it does not surface, naming the illegal edge" do
    metadata = metadata_with([%w[eikogram-emf-ffi eikopixel normal]], extra_members: ["eikopixel"])
    Dir.mktmpdir do |dir|
      path = File.join(dir, "metadata.json")
      File.write(path, JSON.generate(metadata))
      output, status = run_script("--metadata-file", path)
      expect(status).not_to be_success
      expect(output).to include("ILLEGAL EDGE: eikogram-emf-ffi --(normal)--> eikopixel")
      expect(output).to include("it may depend only on the crates it surfaces")
    end
  end
end
