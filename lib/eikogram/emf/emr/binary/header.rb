# frozen_string_literal: true

require "bindata"
require_relative "../header_layout"

module Eikogram
  module Emf
    module Emr
      module Binary
        # EMF metafile header record. The fixed portion is 88 bytes ending at
        # szlMillimeters. nSize includes any UTF-16LE description following
        # the fixed fields, so the description can delimit the extensions.
        class Header < BinData::Record
          endian :little
          uint32 :i_type                # 1
          uint32 :n_size                # total record size in bytes
          rectl :rcl_bounds             # bounding rectangle in device units
          rectl :rcl_frame              # bounding rectangle in 0.01 mm units
          uint32 :d_signature           # 0x464D4520 (" EMF")
          uint32 :n_version             # 0x00010000 typical
          uint32 :n_bytes               # metafile size in bytes
          uint32 :n_records             # total record count
          uint16 :n_handles             # graphics object count + 1
          uint16 :s_reserved            # must be 0
          uint32 :n_description         # UTF-16LE char count of description (0 if none)
          uint32 :off_description       # byte offset to description from record start
          uint32 :n_pal_entries         # palette entries (used by EMR_EOF)
          size_l :szl_device            # reference device size in pixels
          size_l :szl_millimeters       # reference device size in 0.01 mm
          # Win95-and-later fields (absent in 88-byte headers).
          uint32 :cb_pixel_format, onlyif: -> { fields_end > 88 }       # PixelFormatDescriptor size, 0 if none
          uint32 :off_pixel_format, onlyif: -> { fields_end > 88 }      # offset to PixelFormatDescriptor
          uint32 :b_open_gl, onlyif: -> { fields_end > 88 }             # nonzero if OpenGL records present
          # Win98-and-later field (absent in 100-byte headers).
          size_l :szl_micrometers, onlyif: -> { fields_end > 100 } # device size in micrometers
          # Capture any trailing bytes beyond the declared optional fields.
          rest :trailing

          def fields_end
            HeaderLayout.fixed_size(n_size, n_description, off_description) || raise(IOError, "incomplete EMF header fields")
          end
        end
      end
    end
  end
end
