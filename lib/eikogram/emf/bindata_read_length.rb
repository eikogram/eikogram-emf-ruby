# frozen_string_literal: true

require "bindata"

module Eikogram
  module Emf
    # BinData hands a field's read length straight to the underlying IO#read,
    # whose length argument is a C long — 32 bits on Windows. A length field
    # read from the document and counted past LONG_MAX (an EmfPlusDrawString
    # CharCount of 0xFFFFFFFF read as CharCount * 2 bytes, an
    # EmfPlusSerializableObject BufferSize) therefore raised RangeError from
    # StringIO#read on Windows, where a 64-bit host returns the short read and
    # BinData::IO::Read#read raises IOError "data truncated" — which the record
    # decoders turn into a ParseError.
    #
    # Past the end of the stream, read only the bytes that remain (or return
    # nil at the end, as IO#read does), so the malformed record takes the same
    # IOError / EOFError path on every platform.
    module BindataReadLength
      module RawIO
        def read(length)
          return super if length.nil?

          remaining = num_bytes_remaining
          return super if length <= remaining

          remaining.zero? ? nil : super(remaining)
        end
      end

      BinData::IO::RawIO.prepend(RawIO)
    end
  end
end
