# frozen_string_literal: true

require "spec_helper"
require_relative "../support/emf_plus_generated_fixtures"
require_relative "../support/wmf_point_arrays"

RSpec.describe "Metafile parse and serialization scaling" do
  include WmfPointArraysSupport

  def emf_stream(records, points = 2)
    fixtures = Eikogram::Emf::SpecSupport::EmfPlusGeneratedFixtures
    header = [4, 28 + (8 * points), 0, 0, records, 1, points].pack("V7")
    tail = [1, 1].pack("V2") * (points - 1)
    # Distinct records make a per-record Array#index scan the preceding records.
    body = Array.new(records) do |index|
      header + [index, 0].pack("V2") + tail
    end.join + fixtures::EOF_RECORD
    fixtures.header_bytes(88 + body.bytesize, records + 2) + body
  end

  def wmf_stream(records)
    # Fixed-size META_TEXTOUT payloads expose the cost of copying the growing output.
    text = "x" * 512
    prefix = [6 + (text.bytesize / 2), 0x0521, text.bytesize].pack("Vv2") + text
    geometry_file(Array.new(records) { |index| prefix + [0, index].pack("v2") })
  end

  def wmf_polyline(points)
    geometry_file([point_array_record(0x0325, [points], Array.new(points, [1, 1]))])
  end

  def measure
    started = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID)
    before = GC.stat(:total_allocated_objects)
    result = yield
    allocations = GC.stat(:total_allocated_objects) - before
    elapsed = Process.clock_gettime(Process::CLOCK_PROCESS_CPUTIME_ID) - started
    [result, { allocations: allocations, seconds: elapsed }]
  end

  def sample(bytes)
    GC.start
    metafile, parse = measure do
      parsed = Eikogram::Emf.parse(bytes)
      yield parsed if block_given?
      parsed
    end
    GC.start
    output, serialize = measure { Eikogram::Emf.serialize(metafile) }
    expect(output).to eq(bytes)
    { parse: parse, serialize: serialize }
  end

  def check_growth(small, large, &decode)
    # Warm autoloads and generated packers before collecting independent round trips.
    sample(small, &decode)
    pairs = Array.new(5) { [sample(small, &decode), sample(large, &decode)] }
    # Quadrupling gives 4x linear vs 16x quadratic. Allocations are the primary
    # signal. Ignore a single unusually fast baseline and use the best large
    # time so that pauses have to persist across all five trials to trip the gate.
    %i[parse serialize].each do |operation|
      allocations = pairs.map do |baseline, expanded|
        expanded[operation][:allocations].fdiv(baseline[operation][:allocations])
      end.sort[2]
      baseline_time = pairs.map { |baseline, _| baseline[operation][:seconds] }.sort[1]
      fastest_large = pairs.map { |_, expanded| expanded[operation][:seconds] }.min
      seconds = fastest_large.fdiv(baseline_time)
      expect(allocations).to be < 6, "#{operation} allocations grew by #{allocations}x (limit 6x)"
      expect(seconds).to be < 8, "#{operation} CPU time grew by #{seconds}x (limit 8x)"
    end
  end

  def stub_serialization_times(*times)
    baseline = { allocations: 1000, seconds: 0.001 }
    expanded = { allocations: 4000, seconds: 0.004 }
    small = { parse: baseline, serialize: baseline }
    large = times.map do |seconds|
      { parse: expanded, serialize: expanded.merge(seconds: seconds) }
    end
    allow(self).to receive(:sample).with(:small).and_return(small)
    allow(self).to receive(:sample).with(:large).and_return(*large)
  end

  it "tolerates two slow serialization samples when allocations scale linearly" do
    stub_serialization_times(0.003, 0.028, 0.048, 0.028, 0.048)
    check_growth(:small, :large)
  end

  it "detects sustained copying costs even when the number of allocated objects grows linearly" do
    stub_serialization_times(0.009, 0.009, 0.009)
    expect { check_growth(:small, :large) }.to raise_error(RSpec::Expectations::ExpectationNotMetError, /serialize CPU time/)
  end

  describe "emf_stream" do
    it "scales linearly from 1,024 to 4,096 distinct polylines" do
      check_growth(emf_stream(1024), emf_stream(4096))
    end

    it "scales linearly from 7,500 to 30,000 decoded points in one polyline" do
      check_growth(emf_stream(1, 7500), emf_stream(1, 30_000)) do |metafile|
        # Reading a coordinate materializes both the lazy wire and its point array.
        metafile.records.first.wire.aptl.last.x.value
      end
    end
  end

  describe "wmf_stream" do
    it "scales linearly from 1,024 to 4,096 distinct text records" do
      check_growth(wmf_stream(1024), wmf_stream(4096))
    end

    it "scales linearly from 7,500 to 30,000 points in one polyline" do
      check_growth(wmf_polyline(7500), wmf_polyline(30_000))
    end
  end
end
