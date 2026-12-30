# frozen_string_literal: true

require "spec_helper"
require_relative "../conformance/support/rule_cases"

RSpec.describe Eikogram::Emf::Conform do
  let(:crafted) { Eikogram::Emf::SpecSupport::CraftedEmf }
  let(:cases) { Eikogram::Emf::SpecSupport::RuleCases.cases }
  let(:valid_bytes) { crafted.build }
  let(:broken_bytes) { cases.fetch("emf.record.undefined_type") }

  describe ".validate" do
    it "returns a LensCore diagnostics v1 report" do
      report = described_class.validate(valid_bytes)

      expect(report).to be_a(LensCore::Report)
      expect(report.valid).to be(true)
      expect(report.diagnostics).to eq([])
      expect(report.producer.name).to eq("eikogram-emf-conform")
      expect(report.producer.version).to eq(Eikogram::Emf::Conform::VERSION)
      expect(report.profile.id).to eq("emf-strict")
      expect(report.profile.citations.map(&:uri))
        .to include("https://learn.microsoft.com/en-us/openspecs/" \
                    "windows_protocols/ms-emf/")
    end

    it "maps a finding to a lens_core diagnostic" do
      report = described_class.validate(broken_bytes)

      expect(report.valid).to be(false)
      diagnostic = report.diagnostics.first
      expect(diagnostic).to be_a(LensCore::Diagnostic)
      expect(diagnostic.severity).to eq("error")
      expect(diagnostic.kind).to eq(diagnostic.kind.to_s)
      expect(diagnostic.requirement_id).to start_with("emf.")
      expect(diagnostic.message).to be_a(String)
      expect(diagnostic.context["format"]).to eq("emf")
      expect(diagnostic.context["spec_citation"]).to start_with("MS-EMF")
      expect(diagnostic.citations.first.uri)
        .to eq("https://learn.microsoft.com/en-us/openspecs/" \
               "windows_protocols/ms-emf/")
    end

    it "carries a binary location with the file offset" do
      report = described_class.validate(broken_bytes)
      diagnostic = report.diagnostics.first

      expect(diagnostic.location.type).to eq("binary")
      expect(diagnostic.location.byte_offset).to eq(88)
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
      expect(tolerant.diagnostics.first.context["waiver"]).to be_a(String)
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

    it "round-trips the report through the lens_core v1 schema" do
      report = described_class.validate(broken_bytes)
      parsed = LensCore::Report.from_h(JSON.parse(JSON.generate(report.to_h)))

      expect(parsed.to_h).to eq(report.to_h)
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
  end

  describe ".check" do
    it "returns the internal conformance report" do
      report = described_class.check(valid_bytes, now: Time.at(0))

      expect(report).to be_a(Eikogram::Emf::Conformance::Report)
      expect(report.to_h["tool"]).to eq("emf")
      expect(report.valid?).to be(true)
    end
  end
end
