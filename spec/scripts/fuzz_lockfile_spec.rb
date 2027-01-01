# frozen_string_literal: true

require "open3"
require "spec_helper"

RSpec.describe "Vendored fuzz workspace" do
  def check_lockfile(path = ENV.fetch("PATH", ""))
    manifest = File.expand_path("../../emf-rs/fuzz/Cargo.toml", __dir__)
    output, status = Open3.capture2e({ "PATH" => path }, "cargo", "tree", "--locked",
                                     "--manifest-path", manifest, "--depth", "1")

    expect(status).to be_success, output
  rescue Errno::ENOENT
    skip "cargo is not on PATH"
  end

  it "resolves the stable corpus dependencies with the committed lockfile" do
    check_lockfile
  end

  it "skips the lockfile check when cargo is not on PATH" do
    expect(self).to receive(:skip).with("cargo is not on PATH")
    check_lockfile("")
  end
end
