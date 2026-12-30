# frozen_string_literal: true

require "spec_helper"

RSpec.describe "docs/format-coverage/counters.md" do
  let(:path) { File.expand_path("../../../docs/format-coverage/counters.md", __dir__) }
  let(:content) { File.read(path) }

  it "holds the table Coverage.to_markdown prints; regenerate with `rake coverage:report`" do
    table = content.lines.select { |line| line.start_with?("|") }.join.chomp
    expect(table).to eq(Eikogram::Emf::Coverage.to_markdown)
  end

  it "is stamped with a release version" do
    expect(content).to match(/eikogram-emf \d+\.\d+\.\d+/)
  end
end
