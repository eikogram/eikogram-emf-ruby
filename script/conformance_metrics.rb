#!/usr/bin/env ruby
# frozen_string_literal: true

# Measures the shipped EMF conformance profiles from the library itself.
#
# Output is deterministic JSON (no timestamps, sorted keys). The committed
# data/conformance_metrics.json is this script's output; the spec suite fails
# when the committed file and a fresh measurement differ.
#
# Measures, per shipped profile (strict, tolerant):
#
#   rules         Declared requirement rules of the lens: every row of the
#                 requirement manifest (lib/eikogram/emf/conformance/manifest).
#   registered    Manifest rules whose status is implemented and whose id
#                 resolves to a registered rule in the shipped Registry.
#   fixtures      The WMF resilience seed corpus under
#                 emf-rs/fuzz/seeds/wmf-resilience whose expected verdicts the
#                 spec suite pins (a valid fixture validates with no errors,
#                 an invalid fixture validates with at least one error).
#   requirements  The manifest's declared requirements by status.
#   downgraded    Registered rules the profile downgrades to a warning:
#                 tolerant downgrades every rule carrying a tolerant_reason,
#                 strict downgrades none.

require "json"
require_relative "../lib/eikogram/emf"

module ConformanceMetrics
  ROOT = File.expand_path("..", __dir__).freeze
  SCHEMA = 1
  SOURCE = "https://github.com/eikogram/eikogram-emf-ruby"
  FIXTURES = File.join(ROOT, "emf-rs/fuzz/seeds/wmf-resilience").freeze

  # The verdicts the spec suite pins for the WMF resilience corpus.
  FIXTURE_VERDICTS = {
    "bitmap-short-record.wmf" => { strict: :invalid, tolerant: :invalid },
    "file-size.wmf" => { strict: :invalid, tolerant: :valid },
    "header-size.wmf" => { strict: :invalid, tolerant: :invalid },
    "max-record.wmf" => { strict: :invalid, tolerant: :valid },
    "missing-eof.wmf" => { strict: :invalid, tolerant: :invalid },
    "negative-text-count.wmf" => { strict: :invalid, tolerant: :valid },
    "placeable-checksum.wmf" => { strict: :invalid, tolerant: :valid },
    "valid-bitmap-placeable.wmf" => { strict: :valid, tolerant: :valid },
    "valid-bitmap-standard.wmf" => { strict: :valid, tolerant: :valid },
    "valid-geometry-placeable.wmf" => { strict: :valid, tolerant: :valid },
    "valid-geometry-standard.wmf" => { strict: :valid, tolerant: :valid },
    "valid-text-placeable.wmf" => { strict: :valid, tolerant: :valid },
    "valid-text-standard.wmf" => { strict: :valid, tolerant: :valid },
    "valid-unknown-placeable.wmf" => { strict: :invalid, tolerant: :valid },
    "valid-unknown-standard.wmf" => { strict: :invalid, tolerant: :valid },
    "zero-record.wmf" => { strict: :invalid, tolerant: :invalid }
  }.freeze

  module_function

  def build
    {
      "schema" => SCHEMA,
      "source" => SOURCE,
      "generated_by" => "script/conformance_metrics.rb",
      "definitions" => definitions,
      "profiles" => profiles.map { |name| measure(name) }
    }
  end

  def definitions
    {
      "rules" => "Declared requirement rules of the lens: every row of the requirement " \
                 "manifest under lib/eikogram/emf/conformance/manifest, across the emf, " \
                 "emf_plus and wmf formats.",
      "registered_percent" => "Percentage of the manifest's declared requirements whose " \
                              "status is implemented and whose id resolves to a registered " \
                              "rule in Eikogram::Emf::Conformance::Registry.default.",
      "fixture_pass_percent" => "Percentage of the WMF resilience seed corpus fixtures in " \
                                "emf-rs/fuzz/seeds/wmf-resilience that receive the verdict the " \
                                "spec suite pins: a valid fixture validates with no errors, an " \
                                "invalid fixture validates with at least one error.",
      "requirements" => "The manifest's declared requirements by status: implemented (a " \
                        "registered rule), blocked:model (needs a public model accessor), " \
                        "not_checkable (no input can violate it), deferred (readable from the " \
                        "model, no rule written yet).",
      "downgraded_rules" => "Registered rules the profile reports as warnings instead of " \
                            "errors: tolerant downgrades every rule that carries a " \
                            "tolerant_reason, strict downgrades none."
    }
  end

  def profiles
    Eikogram::Emf::Conformance::Profile::ALL.keys.map(&:to_s).sort
  end

  def measure(name)
    profile = name.to_sym
    rows = manifest_rows
    registered = registered_ids
    {
      "profile" => name,
      "description" => descriptions.fetch(profile),
      "specification" => nil,
      "rules" => rows.size,
      "registered" => registered,
      "registered_percent" => percent(registered, rows.size),
      "fixtures" => fixture_measure(profile),
      "requirements" => rows.map(&:status).tally,
      "downgraded_rules" => downgraded_rules(profile)
    }
  end

  def descriptions
    { strict: "Strict profile: every registered rule at its declared severity over the WMF, EMF and EMF+ rules",
      tolerant: "Tolerant profile: rules carrying a tolerant reason downgraded to warnings over the WMF, EMF and EMF+ rules" }
  end

  def manifest_rows
    @manifest_rows ||= Eikogram::Emf::Conformance::Manifest.rows
  end

  def registry
    @registry ||= Eikogram::Emf::Conformance::Registry.default
  end

  def registered_ids
    @registered_ids ||= manifest_rows.count do |row|
      row.implemented? && registry[row.id]
    end
  end

  def downgraded_rules(profile)
    return 0 unless profile == :tolerant

    registry.count(&:tolerant_reason)
  end

  def fixture_measure(profile)
    passed = FIXTURE_VERDICTS.count do |name, verdicts|
      fixture_passes?(File.join(FIXTURES, name), profile, verdicts.fetch(profile))
    end
    total = FIXTURE_VERDICTS.size
    { "total" => total, "passed" => passed, "percent" => percent(passed, total) }
  end

  def fixture_passes?(path, profile, expected)
    report = Eikogram::Emf::Conformance.check(path, profile: profile)
    report.valid? == (expected == :valid)
  rescue StandardError
    false
  end

  def percent(part, whole)
    return 0.0 if whole.zero?

    (100.0 * part / whole).round(1)
  end

  def canonical(value)
    case value
    when Hash then value.keys.sort.to_h { |key| [key, canonical(value[key])] }
    when Array then value.map { |item| canonical(item) }
    else value
    end
  end

  def json
    @json ||= "#{JSON.pretty_generate(canonical(build))}\n"
  end
end

if $PROGRAM_NAME == __FILE__
  File.write(ARGV.fetch(0), ConformanceMetrics.json) if ARGV[0]
  puts ConformanceMetrics.json unless ARGV[0]
end
