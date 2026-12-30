# frozen_string_literal: true

require "spec_helper"
require "tmpdir"
require_relative "conformance/support/crafted_emf"
require_relative "conformance/support/rule_cases"

RSpec.describe Eikogram::Emf do
  let(:crafted) { Eikogram::Emf::SpecSupport::CraftedEmf }
  let(:cases) { Eikogram::Emf::SpecSupport::RuleCases.cases }
  let(:valid_bytes) { crafted.build }
  let(:broken_bytes) { cases.fetch("emf.record.undefined_type") }

  describe ".validate" do
    it "returns the lens_core diagnostics report for the strict profile by default" do
      report = described_class.validate(valid_bytes)

      expect(report).to be_a(LensCore::Report)
      expect(report.valid).to be(true)
      expect(report.profile.id).to eq("emf-strict")
      expect(report.producer.name).to eq("eikogram-emf-conform")
      expect(report.producer.version).to eq(Eikogram::Emf::Conform::VERSION)
    end

    it "accepts raw bytes, a path, a Pathname and a parsed Metafile alike" do
      path = File.join(Dir.mktmpdir, "ok.emf")
      File.binwrite(path, valid_bytes)

      reports = [valid_bytes, path, Pathname.new(path), described_class.parse(valid_bytes)]
                .map { |input| described_class.validate(input) }

      expect(reports.map(&:valid)).to all(be(true))
      expect(reports.map { |r| r.profile.id }).to all(eq("emf-strict"))
    end

    it "maps a finding to the same diagnostics the conformance engine reports" do
      engine = Eikogram::Emf::Conformance.check(broken_bytes, now: Time.utc(2026, 12, 29))
      lens = described_class.validate(broken_bytes)

      expect(lens.valid).to be(false)
      expect(lens.diagnostics.map(&:requirement_id))
        .to eq(engine.diagnostics.map(&:requirement_id))
      expect(lens.diagnostics.first.location.byte_offset).to eq(88)
    end

    it "downgrades tolerant rules to warnings under the tolerant profile" do
      bytes = cases.fetch("emf.header.bytes")
      strict = described_class.validate(bytes, profile: :strict)
      tolerant = described_class.validate(bytes, profile: :tolerant)

      expect(strict.profile.id).to eq("emf-strict")
      expect(tolerant.profile.id).to eq("emf-tolerant")
      expect(strict.valid).to be(false)
      expect(tolerant.valid).to be(true)
      expect(tolerant.diagnostics.map(&:severity)).to eq(["warning"])
    end

    it "rejects an unknown profile" do
      expect { described_class.validate(valid_bytes, profile: :loose) }
        .to raise_error(ArgumentError, /unknown conformance profile/)
    end

    it "passes the caller timestamp through and never defaults it" do
      time = Time.utc(2026, 12, 29, 12, 0, 0)
      report = described_class.validate(valid_bytes, timestamp: time)

      expect(report.timestamp).to eq(time)
      expect(described_class.validate(valid_bytes).timestamp).to be_nil
    end
  end

  describe ".validate_file" do
    it "validates the metafile at a file path or a Pathname" do
      path = File.join(Dir.mktmpdir, "broken.emf")
      File.binwrite(path, broken_bytes)

      reports = [path, Pathname.new(path)].map { |input| described_class.validate_file(input) }

      expect(reports.map(&:valid)).to all(be(false))
      expect(reports.map { |r| r.diagnostics.first.requirement_id }.uniq)
        .to eq(["emf.record.undefined_type"])
      expect(reports.map { |r| r.profile.id }).to all(eq("emf-strict"))
    end

    it "takes the same profile and timestamp arguments as validate" do
      path = File.join(Dir.mktmpdir, "ok.emf")
      File.binwrite(path, valid_bytes)
      time = Time.utc(2026, 12, 30, 9, 0, 0)

      report = described_class.validate_file(path, profile: :tolerant, timestamp: time)

      expect(report.profile.id).to eq("emf-tolerant")
      expect(report.timestamp).to eq(time)
    end

    it "rejects an unknown profile" do
      expect { described_class.validate_file(valid_bytes, profile: :loose) }
        .to raise_error(ArgumentError, /unknown conformance profile/)
    end
  end
end
