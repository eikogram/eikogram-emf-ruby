# frozen_string_literal: true

module Eikogram
  module Emf
    module Conform
      # Runs the EMF conformance rules and adapts the report to lens_core
      # diagnostics v1.
      module Validator
        class << self
          def call(input, profile: :strict, timestamp: nil,
                   registry: Conformance::Registry.default)
            now = timestamp || Time.now
            report = Conformance.check(
              input, profile: profile, registry: registry, now: now
            )
            LensReport.call(report, timestamp: timestamp)
          end
        end
      end
    end
  end
end
