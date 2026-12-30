# frozen_string_literal: true

module Eikogram
  module Emf
    module Emr
      # An in-bounds description ends the space available for fixed fields.
      # As in the native reader, a partial extension is a malformed header.
      module HeaderLayout
        module_function

        def fixed_size(size, chars, offset)
          described = chars.positive? && offset >= 88 && offset + (2 * chars) <= size
          boundary = described ? offset : size
          return 108 if boundary >= 108
          return boundary if [88, 100].include?(boundary)

          nil
        end
      end
    end
  end
end
