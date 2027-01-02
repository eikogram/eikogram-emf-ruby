# frozen_string_literal: true

require "spec_helper"
require "open3"
require_relative "../../support/serialization_manifest"

RSpec.describe SerializationManifest do
  let(:expected) { JSON.parse(File.read(described_class::PATH)) }

  it "matches the canonical SHA-256 twice on the same model" do
    actual = described_class.capture do |model, path|
      first = described_class.digest(model)
      second = described_class.digest(model)
      expect([first, second]).to eq([expected.fetch(path)] * 2), "#{path}: #{first}, #{second} vs #{expected.fetch(path)}"
      first
    end
    expect(actual).to eq(expected)
  end

  it "matches the canonical SHA-256 in a fresh Ruby with a different locale and time zone" do
    env = {
      "LC_ALL" => ENV["LC_ALL"] == "C" ? "en_US.UTF-8" : "C",
      "TZ" => ENV["TZ"] == "JST-9" ? "UTC0" : "JST-9"
    }
    script = File.expand_path("../../support/serialization_manifest.rb", __dir__)
    out, err, status = Open3.capture3(env, RbConfig.ruby, "-I", File.expand_path("../../../lib", __dir__), script)
    expect(status).to be_success, err
    expect(JSON.parse(out)).to eq(expected)
  end
end
