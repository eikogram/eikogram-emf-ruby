# frozen_string_literal: true

module Eikogram
  module Emf
    # The embedded EMF conformance lens: validates a metafile against the
    # Microsoft WMF/EMF/EMF+ specifications through the
    # Eikogram::Emf::Conformance engine and renders the findings as lens_core
    # diagnostics v1.
    #
    #   Eikogram::Emf.validate("file.emf", profile: :tolerant)   # => LensCore::Report
    #
    # The lens is a read-only view over the EMF model: the engine's rules read
    # only the public Eikogram::Emf::Model API (records, wire fields,
    # Metafile#errors, Metafile#emf_plus_stream); they never touch a
    # backend-specific class.
    module Conform
      # Raised when the lens cannot produce a report (lens_core missing).
      class Error < StandardError; end

      autoload :VERSION, "eikogram/emf/conform/version"
      autoload :Validator, "eikogram/emf/conform/validator"
      autoload :LensReport, "eikogram/emf/conform/lens_report"
      autoload :LensCitations, "eikogram/emf/conform/lens_citations"

      class << self
        # Validate a metafile and return a +LensCore::Report+.
        #
        # +input+ is a file path, raw bytes or a parsed
        # +Eikogram::Emf::Model::Metafile+. +profile+ is +:strict+ or
        # +:tolerant+. +timestamp+ is caller-supplied and never defaulted.
        def validate(input, profile: :strict, timestamp: nil)
          Validator.call(input, profile: profile, timestamp: timestamp)
        end

        # Validate the metafile stored at +file_path+ (a String path or a
        # Pathname) and return a +LensCore::Report+; same +profile+ and
        # +timestamp+ contract as +validate+.
        def validate_file(file_path, profile: :strict, timestamp: nil)
          Validator.call(file_path, profile: profile, timestamp: timestamp)
        end

        # The internal conformance report (the svg_conform report shape) for
        # one metafile: the Eikogram::Emf::Conformance engine the lens runs on.
        #
        # @param input [String, Pathname, Eikogram::Emf::Model::Metafile] a file path, raw bytes or a parsed metafile
        # @param profile [Symbol] :strict (spec-conformant only) or :tolerant (accepts the real-world corpus)
        # @param registry [Eikogram::Emf::Conformance::Registry] rule set; defaults to every rule file under conformance/rules
        # @return [Eikogram::Emf::Conformance::Report]
        def check(input, profile: :strict, registry: Conformance::Registry.default, now: Time.now)
          Conformance.check(input, profile: profile, registry: registry, now: now)
        end
      end
    end
  end
end
