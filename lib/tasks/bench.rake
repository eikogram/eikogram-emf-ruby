# frozen_string_literal: true

desc "Run the Ruby and native parser budget gate and write tmp/bench/summary.json"
task :bench do
  require_relative "../../bench/check_regression"

  sh "cargo", "build", "--release", "--locked", "-p", "eikogram-emf-ffi", "--manifest-path", "emf-rs/Cargo.toml"
  extension = RUBY_PLATFORM.include?("darwin") ? "dylib" : "so"
  library = File.expand_path("emf-rs/target/release/libeikogram_emf_ffi.#{extension}")
  policy = CheckRegression::Policy.new(CheckRegression.load_json(CheckRegression::DEFAULT_POLICY))
  fixtures = %w[spec/fixtures/simple/image1.emf spec/fixtures/emf/test-031.emf spec/fixtures/wmf/placeable-line.wmf]
  over_budget = false
  summary = %w[ruby native].flat_map do |backend|
    report = "tmp/bench/parser-#{backend}.json"
    trend = "tmp/bench/summary-#{backend}.json"
    sh({ "EMF_NATIVE_LIBRARY" => library }, RbConfig.ruby, "bench/parser.rb",
       "--manifest", "spec/fixtures/manifest.json", "--backend", backend, "--output", report,
       *fixtures.flat_map { |path| ["--fixture", path] },
       "--iterations", policy.min_samples.to_s, "--warmups", policy.data.dig("sampling", "warmups").to_s,
       "--cold-runs", "1", "--series-timeout", "1200", "--rss-limit-mb", "2048")
    status = CheckRegression.run(["--budgets-only", "--candidate", report, "--summary-json", trend,
                                  "--output", "tmp/bench/verdict-#{backend}.json"])
    abort "Invalid #{backend} budget comparison" unless status.zero? || status == 1

    over_budget ||= status == 1
    CheckRegression.load_json(trend)
  end
  File.write("tmp/bench/summary.json", JSON.pretty_generate(summary))
  next unless over_budget

  abort "Parser benchmark over_budget" unless ENV["PERF_BUDGET_OVERRIDE"] == "true"
  warn "Parser benchmark over_budget (perf-budget-override)"
end
