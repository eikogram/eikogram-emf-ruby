# frozen_string_literal: true

require "spec_helper"
require_relative "../../../../script/conformance_metrics"

RSpec.describe ConformanceMetrics do
  let(:committed_path) do
    File.expand_path("../../../../data/conformance_metrics.json", __dir__)
  end
  let(:committed) { JSON.parse(File.read(committed_path)) }
  let(:measured) { JSON.parse(described_class.json) }

  it "matches the committed measurement byte for byte when regenerated" do
    expect(described_class.json).to eq(File.read(committed_path)),
                                    "data/conformance_metrics.json is stale; run `rake conformance:metrics`"
  end

  it "measures every shipped profile once, ordered by name" do
    names = measured.fetch("profiles").map { |row| row.fetch("profile") }
    expect(names).to eq(%w[strict tolerant])
    expect(names).to eq(Eikogram::Emf::Conformance::Profile::ALL.keys.map(&:to_s).sort)
  end

  it "states a definition for every measure it publishes" do
    expect(measured.fetch("definitions").keys).to match_array(
      %w[downgraded_rules fixture_pass_percent registered_percent requirements rules]
    )
    expect(measured.fetch("definitions").values)
      .to all(be_a(String).and(satisfy { |s| s.end_with?(".") }))
  end

  it "derives every percentage from its published counts" do
    measured.fetch("profiles").each do |row|
      rows = Eikogram::Emf::Conformance::Manifest.rows
      expect(row.fetch("rules")).to eq(rows.size)
      expect(row.fetch("registered")).to be <= row.fetch("rules")
      expected = (100.0 * row.fetch("registered") / row.fetch("rules")).round(1)
      expect(row.fetch("registered_percent")).to eq(expected)
      expect(row.fetch("requirements").values.sum).to eq(rows.size)

      fixtures = row.fetch("fixtures")
      expected_fixtures = (100.0 * fixtures.fetch("passed") / fixtures.fetch("total")).round(1)
      expect(fixtures.fetch("percent")).to eq(expected_fixtures)
      expect(fixtures.fetch("passed")).to be <= fixtures.fetch("total")
    end
  end

  it "names an existing fixture for every pinned verdict" do
    described_class::FIXTURE_VERDICTS.each_key do |name|
      expect(File.file?(File.join(described_class::FIXTURES, name))).to be(true), name
    end
  end

  it "publishes the data file as the script builds it" do
    expect(measured).to eq(committed)
  end
end
