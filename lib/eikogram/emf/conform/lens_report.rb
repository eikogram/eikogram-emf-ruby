# frozen_string_literal: true

begin
  require "lens_core"
rescue LoadError => e
  raise Eikogram::Emf::Conform::Error,
        "Eikogram::Emf::Conform.validate requires lens_core: #{e.message}"
end

module Eikogram
  module Emf
    module Conform
      # Adapts the internal conformance report to LensCore diagnostics v1.
      module LensReport
        # The name of the producing gem, as the report's producer carries it.
        PRODUCER_NAME = "eikogram-emf"

        class << self
          def call(report, timestamp: nil)
            LensCore::Report.new(
              producer: producer,
              profile: LensCore::Profile.new(
                id: "emf-#{report.profile}", citations: LensCitations.profile
              ),
              valid: report.valid?, timestamp: timestamp,
              diagnostics: report.diagnostics.map { |d| convert(d) }
            )
          end

          private

          def producer
            LensCore::Producer.new(name: PRODUCER_NAME,
                                   version: Eikogram::Emf::VERSION)
          end

          def convert(diagnostic)
            LensCore::Diagnostic.new(
              severity: diagnostic.severity.to_s,
              kind: diagnostic.kind.to_s,
              requirement_id: diagnostic.requirement_id,
              message: utf8(diagnostic.message),
              citations: LensCitations.for_clause(diagnostic.spec_citation),
              context: context(diagnostic),
              location: location(diagnostic)
            )
          end

          def context(diagnostic)
            {
              "format" => diagnostic.format.to_s,
              "record_index" => diagnostic.record_index,
              "record_type" => diagnostic.record_type,
              "spec_citation" => diagnostic.spec_citation,
              "waiver" => diagnostic.waiver
            }.compact
          end

          def location(diagnostic)
            return if diagnostic.offset.nil? && diagnostic.record_index.nil?

            LensCore::Location.binary(
              byte_offset: diagnostic.offset,
              record_index: diagnostic.record_index,
              record_type: diagnostic.record_type&.to_s
            )
          end

          def utf8(value)
            value.to_s.dup.force_encoding(Encoding::UTF_8).scrub
          end
        end
      end
    end
  end
end
