# frozen_string_literal: true

require "spec_helper"
require_relative "../../support/conformance_parity"
require_relative "../../support/native_library_context"
require_relative "../../support/native_wmf"
require_relative "conformance/support/emf_plus_builder"

RSpec.describe "Unknown WMF and EMF+ record diagnostics" do
  include NativeWmfSupport

  let(:plus) { Eikogram::Emf::SpecSupport::EmfPlusBuilder }
  let(:crafted) { Eikogram::Emf::SpecSupport::CraftedEmf }
  let(:move) { native_wmf_record(0x0214, [3, 7].pack("s<2")) }
  let(:bad_text) { native_wmf_record(0x0521, [-1, 3, 7].pack("s<3")) }
  let(:wide) { plus.record(0x403A, flags: 1, body: [1, 2, 3, 4].pack("s<4")) }

  def expect_preserved(bytes, format:, code:, name:, index:, offset:)
    metafile = Eikogram::Emf.parse(bytes)
    expect(metafile.diagnostics).to contain_exactly(
      have_attributes(format: format, record_code: code, record_type: name, record_index: index,
                      byte_offset: offset, disposition: :preserved_unknown)
    )
    expect(metafile.errors).to be_empty
    expect(Eikogram::Emf.serialize(metafile)).to eq(bytes)
  end

  opaque_types = {
    0x7FFF => "EMFPLUS_UNKNOWN(0x7FFF)",
    0x4005 => "EmfPlusMultiFormatStart",
    0x4006 => "EmfPlusMultiFormatSection",
    0x4007 => "EmfPlusMultiFormatEnd",
    0x4037 => "EmfPlusStrokeFillPath",
    0x403A => "EmfPlusSetTSClip"
  }

  %w[ruby native].each do |backend|
    context "with the #{backend} backend" do
      include_context "with native library" if backend == "native"

      around do |example|
        ConformanceParity.with_backend(backend, backend == "native" ? library : nil) { example.run }
      end

      it "reports the full unknown WMF function after a known function" do
        bytes = native_wmf_bytes([move, native_wmf_record(0x80FE, "abcd")])
        expect_preserved(bytes, format: :wmf, code: 0x80FE, name: "WMF_UNKNOWN(0x80FE)", index: 2, offset: 18 + move.bytesize)
      end

      it "keeps a failed WMF text decode distinct from an unknown function" do
        bytes = native_wmf_bytes([native_wmf_record(0x80FE, "abcd"), bad_text])
        metafile = Eikogram::Emf.parse(bytes)
        expect(metafile.diagnostics.map(&:disposition)).to eq(%i[preserved_unknown preserved_raw])
        expect(Eikogram::Emf.serialize(metafile)).to eq(bytes)
      end

      it "ignores a compressed clip in the comment tail beyond cbData" do
        data = "EMF+".b + plus.header + plus.record(0x7FFF)
        tail = plus.record(0x403A, flags: 0x8001, body: "abcd")
        comment = crafted.record(70, [data.bytesize].pack("V") + data + tail)
        bytes = crafted.build(records: [comment, plus.comment(plus.eof)])
        expect_preserved(bytes, format: :emf_plus, code: 0x7FFF, name: "EMFPLUS_UNKNOWN(0x7FFF)", index: 1,
                                offset: crafted::HEADER_SIZE + 16 + plus.header.bytesize)
      end

      opaque_types.each do |code, name|
        it "reports #{name} once, leaving the uncompressed clip alone" do
          first = plus.comment(plus.header)
          opaque = plus.record(code, flags: code == 0x403A ? 0x8001 : 0, body: "\x81\x82\x03\x04".b)
          bytes = crafted.build(records: [first, plus.comment(wide, opaque, plus.eof)])
          offset = crafted::HEADER_SIZE + first.bytesize + 16 + wide.bytesize
          expect_preserved(bytes, format: :emf_plus, code: code, name: name, index: 2, offset: offset)
        end
      end
    end
  end
end
