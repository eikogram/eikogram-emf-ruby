# frozen_string_literal: true

require "lens_core"

module Eikogram
  module Emf
    module Conform
      # Citations for the EMF conformance checks: the Microsoft protocol
      # specifications the rules are written against.
      module LensCitations
        MS_EMF_URI =
          "https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-emf/"
        MS_EMFPLUS_URI =
          "https://learn.microsoft.com/en-us/openspecs/windows_protocols/" \
          "ms-emfplus/"
        MS_WMF_URI =
          "https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-wmf/"

        SPECS = {
          emf: [MS_EMF_URI, "MS-EMF: Enhanced Metafile Format"],
          emf_plus: [MS_EMFPLUS_URI, "MS-EMFPLUS: Enhanced Metafile Format Plus"],
          wmf: [MS_WMF_URI, "MS-WMF: Windows Metafile Format"]
        }.freeze

        class << self
          def profile
            SPECS.values.map do |uri, label|
              LensCore::Citation.new(uri: uri, label: label)
            end.freeze
          end

          # The citation for a diagnostic's specification clause.
          def for_clause(clause)
            uri = uri_for(clause.to_s)
            [LensCore::Citation.new(uri: uri, label: clause.to_s)].freeze
          end

          private

          def uri_for(clause)
            case clause
            when /\AMS-EMFPLUS/ then MS_EMFPLUS_URI
            when /\AMS-WMF/ then MS_WMF_URI
            else MS_EMF_URI
            end
          end
        end
      end
    end
  end
end
