# frozen_string_literal: true

require "open3"
require "spec_helper"

RSpec.describe "Vendored fuzz workspace" do
  it "resolves the stable corpus dependencies with the committed lockfile" do
    manifest = File.expand_path("../../emf-rs/fuzz/Cargo.toml", __dir__)
    output, status = Open3.capture2e("cargo", "tree", "--locked", "--manifest-path", manifest, "--depth", "1")

    expect(status).to be_success, output
  end
end
