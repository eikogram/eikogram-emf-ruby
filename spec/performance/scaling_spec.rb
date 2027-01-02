# frozen_string_literal: true

require "spec_helper"
require_relative "../support/emf_plus_generated_fixtures"
require_relative "../support/wmf_point_arrays"

RSpec.describe "Metafile parse and serialization scaling" do
  include WmfPointArraysSupport

  def emf_stream(records, points)
    fixtures = Eikogram::Emf::SpecSupport::EmfPlusGeneratedFixtures
    polyline = [4, 28 + (8 * points), 0, 0, 1, 1, points].pack("V7") + ([1, 1].pack("V2") * points)
    body = (polyline * records) + fixtures::EOF_RECORD
    fixtures.header_bytes(88 + body.bytesize, records + 2) + body
  end

  def wmf_stream(records, points)
    polyline = point_array_record(0x0325, [points], Array.new(points, [1, 1]))
    geometry_file(Array.new(records, polyline))
  end

  def measure
    started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    before = GC.stat(:total_allocated_objects)
    result = yield
    allocations = GC.stat(:total_allocated_objects) - before
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
    [result, { allocations: allocations, seconds: elapsed }]
  end

  def sample(bytes)
    GC.start
    metafile, parse = measure { Eikogram::Emf.parse(bytes) }
    output, serialize = measure { Eikogram::Emf.serialize(metafile) }
    expect(output).to eq(bytes)
    { parse: parse, serialize: serialize }
  end

  def check_growth(small, large)
    # Warm autoloads and generated packers before collecting independent round trips.
    sample(small)
    pairs = Array.new(3) { [sample(small), sample(large)] }
    # Quadrupling gives 4x linear vs 16x quadratic. Allow more noise in the clock.
    limits = { allocations: 6, seconds: 10 }
    %i[parse serialize].each do |operation|
      limits.each do |metric, limit|
        ratios = pairs.map do |baseline, expanded|
          expanded[operation][metric].fdiv(baseline[operation][metric])
        end
        expect(ratios.sort[1]).to be < limit, "#{operation} #{metric} grew by #{ratios.inspect} (limit #{limit}x)"
      end
    end
  end

  %i[emf_stream wmf_stream].each do |builder|
    describe builder do
      it "scales linearly from 1,024 to 4,096 polyline records" do
        check_growth(send(builder, 1024, 2), send(builder, 4096, 2))
      end

      it "scales linearly from 7,500 to 30,000 points in one polyline" do
        check_growth(send(builder, 1, 7500), send(builder, 1, 30_000))
      end
    end
  end
end
