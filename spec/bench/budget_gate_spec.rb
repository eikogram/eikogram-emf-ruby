# frozen_string_literal: true

require "spec_helper"
require "rake"
require "tmpdir"
require_relative "../../bench/check_regression"

RSpec.describe "rake bench" do
  let(:task_file) { File.expand_path("../../lib/tasks/bench.rake", __dir__) }
  let(:policy) { CheckRegression.load_json(CheckRegression::DEFAULT_POLICY) }
  let(:runner) { Object.new.extend(Rake::DSL) }

  around do |example|
    Rake.with_application do
      runner.instance_eval(File.read(task_file), task_file)
      Dir.mktmpdir("budget-gate") { |dir| Dir.chdir(dir) { example.run } }
    end
  end

  before do
    allow(CheckRegression).to receive(:load_json).and_call_original
    allow(CheckRegression).to receive(:load_json).with(CheckRegression::DEFAULT_POLICY).and_return(policy)
    policy.fetch("budgets").fetch("native").each_value { |limits| limits["max_median_ms"] = 0 }
    allow(runner).to receive(:sh).with("cargo", any_args)
    allow(runner).to receive(:sh).with(Hash, RbConfig.ruby, "bench/parser.rb", any_args) do |*args|
      backend = args.fetch(args.index("--backend") + 1)
      fixtures = args.each_cons(2).filter_map { |flag, path| fixture(path) if flag == "--fixture" }
      report = { "kind" => "emf-parser-stage-baseline", "backend" => backend, "fixtures" => fixtures }
      FileUtils.mkdir_p("tmp/bench")
      File.write(args.fetch(args.index("--output") + 1), JSON.generate(report))
    end
  end

  def fixture(path)
    stages = %w[parse parse_to_serialize].to_h { |stage| [stage, { "samples_ns" => [1_000_000] }] }
    { "status" => "ok", "path" => path, "stages" => stages }
  end

  def run_gate(override, error: /over_budget/)
    allow(ENV).to receive(:[]).and_call_original
    allow(ENV).to receive(:[]).with("PERF_BUDGET_OVERRIDE").and_return(override)
    expect { Rake::Task[:bench].invoke }.to output.to_stdout.and output(error).to_stderr
  end

  it "writes both backends' trend rows before failing an over-budget run" do
    expect { run_gate("false") }.to raise_error(SystemExit) { |error| expect(error.status).to eq(1) }
    rows = JSON.parse(File.read("tmp/bench/summary.json"))
    expect(rows.map { |row| row.dig("runner", "backend") }.uniq).to eq(%w[ruby native])
    expect(rows.map { |row| row["fixture"] }.uniq).to contain_exactly(
      "spec/fixtures/simple/image1.emf", "spec/fixtures/emf/test-031.emf", "spec/fixtures/wmf/placeable-line.wmf"
    )
  end

  it "allows an override while retaining the breach and summary" do
    run_gate("true")
    expect(JSON.parse(File.read("tmp/bench/verdict-native.json"))["summary"]).to eq("over_budget" => 4)
    expect(File.size("tmp/bench/summary.json")).to be_positive
  end

  it "fails a malformed comparison even with an override" do
    policy["budgets"]["native"]["missing.emf#parse"] = policy["budgets"]["native"].values.first
    expect { run_gate("true", error: /missing budget workload/) }.to raise_error(SystemExit)
  end
end
