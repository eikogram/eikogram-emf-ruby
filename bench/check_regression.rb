#!/usr/bin/env ruby
# frozen_string_literal: true

require "json"
require "optparse"

# Compare bench/parser.rb reports against absolute budgets and baseline medians.
# Exit status: 0 compared (alerts included while the policy is informational),
# 1 a blocking policy found a budget breach, blocking alert or inconclusive workload,
# 2 malformed input, 3 incomparable reports.
module CheckRegression
  class Malformed < StandardError; end

  DEFAULT_POLICY = File.expand_path("performance-policy.json", __dir__)
  SCHEMA_VERSION = 1
  NS_PER_MS = 1_000_000.0

  module_function

  def median(values)
    sorted = values.sort
    mid = sorted.size / 2
    sorted.size.odd? ? sorted[mid].to_f : (sorted[mid - 1] + sorted[mid]) / 2.0
  end

  def p95(values)
    sorted = values.sort
    sorted[((sorted.size * 0.95).ceil - 1).clamp(0, sorted.size - 1)].to_f
  end

  # Validates the policy and returns it. A blocking policy must be fully calibrated.
  class Policy
    STATUSES = %w[informational blocking].freeze
    BACKENDS = %w[ruby native].freeze
    LIMITS = %w[max_allocated_objects max_median_ms max_peak_rss_mb].freeze

    attr_reader :data

    def initialize(data)
      @data = data
      validate
    end

    def blocking? = data["status"] == "blocking"
    def min_samples = data.dig("sampling", "min_samples")
    def min_baseline_runs = data.dig("sampling", "min_baseline_runs")
    def alert_ratio = data["alert_ratio"]
    def noise_bound = data.dig("noise_bound", "max_relative_spread")
    def budget(backend, workload) = data.dig("budgets", backend, workload)

    def floor_ns(workload)
      ms = data.dig("absolute_floor_ms", "per_workload", workload) || data.dig("absolute_floor_ms", "default")
      ms && (ms * NS_PER_MS)
    end

    private

    def validate
      raise Malformed, "policy is not an object" unless data.is_a?(Hash)
      raise Malformed, "unsupported policy schema_version" unless data["schema_version"] == SCHEMA_VERSION
      raise Malformed, "policy status must be informational or blocking" unless STATUSES.include?(data["status"])

      numbers = { "alert_ratio" => alert_ratio, "sampling.min_samples" => min_samples,
                  "sampling.min_baseline_runs" => min_baseline_runs }
      numbers.each { |name, value| raise Malformed, "policy #{name} must be a positive number" unless positive?(value) }
      raise Malformed, "policy noise bound must be null or positive" unless noise_bound.nil? || positive?(noise_bound)

      validate_budgets(data.fetch("budgets", {}))
      validate_blocking if blocking?
    end

    def validate_budgets(budgets)
      raise Malformed, "policy budgets must be an object" unless budgets.is_a?(Hash)

      budgets.each do |backend, workloads|
        raise Malformed, "invalid budget backend #{backend}" unless BACKENDS.include?(backend) && workloads.is_a?(Hash)

        workloads.each { |name, limits| validate_limits("#{backend} #{name}", limits) }
      end
    end

    def validate_limits(name, limits)
      raise Malformed, "invalid budget for #{name}" unless limits.is_a?(Hash) && limits.keys.sort == LIMITS

      limits.each do |key, value|
        next if value.nil? || (value.is_a?(Numeric) && value.finite? && !value.negative?)

        raise Malformed, "#{name}: #{key} must be null or a non-negative number"
      end
    end

    def validate_blocking
      unset = data.fetch("runner", {}).select { |_, v| v.nil? }.keys
      raise Malformed, "blocking policy has unset runner fields: #{unset.join(', ')}" unless unset.empty?
      raise Malformed, "blocking policy needs a calibrated noise bound" if noise_bound.nil?
      return if data.dig("absolute_floor_ms", "default")

      raise Malformed, "blocking policy needs a default absolute floor"
    end

    def positive?(value) = value.is_a?(Numeric) && value.positive?
  end

  # A parsed bench/parser.rb report reduced to what is compared.
  class Report
    attr_reader :label, :data

    def initialize(data, label)
      @label = label
      @data = data
      raise Malformed, "#{label}: not a parser stage baseline report" unless data.is_a?(Hash) && data["kind"] == "emf-parser-stage-baseline"
      raise Malformed, "#{label}: fixtures must be an array" unless data["fixtures"].is_a?(Array)
    end

    # Run-level identity that must match for any comparison to mean something.
    def identity
      env = data["environment"] || {}
      { "backend" => data["backend"], "timing" => data.dig("method", "timing"), "file_io" => data.dig("method", "file_io"),
        "gc_policy" => data.dig("method", "gc_policy"), "os" => env.dig("os", "sysname"), "arch" => env.dig("os", "machine"),
        "cpu_model" => env["cpu_model"], "cpu_count" => env["cpu_count"], "ruby_platform" => env.dig("ruby", "platform"),
        "native_library_sha256" => data.dig("native_library", "sha256"),
        "manifest_sha256" => data.dig("inputs", "manifest_sha256") }
    end

    # Peak RSS belongs to the fixture child and is shared by its measured stages.
    def workloads
      @workloads ||= data["fixtures"].grep(Hash).select { |f| f["status"] == "ok" }.each_with_object({}) do |fixture, all|
        peak_kb = metric(fixture.dig("memory", "peak_rss_kb"), "peak_rss_kb")
        (fixture["stages"] || {}).each do |stage, body|
          samples = samples_of(fixture, stage, body)
          next unless samples

          all["#{fixture['path']}##{stage}"] = {
            sha256: fixture["sha256"], samples: samples, median_ns: CheckRegression.median(samples),
            metrics: { "allocated_objects" => metric(body["allocated_objects_median"], "allocated_objects_median"),
                       "peak_rss_mb" => peak_kb && (peak_kb / 1024.0) }
          }
        end
      end
    end

    def trend_summary
      runner = identity.slice("arch", "backend", "cpu_count", "cpu_model", "os", "ruby_platform")
      runner["ruby_version"] = data.dig("environment", "ruby", "version")
      workloads.sort.map do |name, workload|
        fixture, _, stage = name.rpartition("#")
        { "repo" => "eikogram/eikogram-emf-ruby", "path" => stage, "fixture" => fixture, "fixture_sha256" => workload[:sha256],
          "revision" => data.dig("revision", "git_sha"), "runner" => runner, "median_ms" => workload[:median_ns] / NS_PER_MS,
          "p95_ms" => CheckRegression.p95(workload[:samples]) / NS_PER_MS, **workload[:metrics] }.sort.to_h
      end
    end

    private

    def metric(value, field)
      return value if value.nil? || (value.is_a?(Numeric) && value.finite? && !value.negative?)

      raise Malformed, "#{label}: invalid #{field}"
    end

    def samples_of(fixture, stage, body)
      samples = body.is_a?(Hash) ? body["samples_ns"] : nil
      return nil if samples.nil? || samples.empty?
      return samples if samples.all?(Numeric)

      raise Malformed, "#{label}: #{fixture['path']}##{stage} has non-numeric samples"
    end
  end

  # Produces the verdict document.
  class Comparison
    def initialize(baselines, candidate, policy)
      @baselines = baselines
      @candidate = candidate
      @policy = policy
    end

    def call
      return verdicts([], budget_results) if @baselines.empty?

      mismatches = identity_mismatches
      verdicts(mismatches, mismatches.empty? ? workload_results : [])
    end

    private

    def verdicts(mismatches, results)
      { "policy_status" => @policy.data["status"], "identity_mismatches" => mismatches, "workloads" => results,
        "summary" => results.map { |r| r["verdict"] }.tally }
    end

    def budget_results
      budgets = @policy.data.dig("budgets", @candidate.data["backend"])
      raise Malformed, "no budgets for candidate backend" if budgets.nil? || budgets.empty?

      budgets.sort.map do |name, limits|
        candidate = @candidate.workloads[name]
        raise Malformed, "missing budget workload: #{name}" unless candidate

        check_budget(name, limits, candidate, {}) || result(name, "ok", "within absolute budgets")
      end
    end

    def identity_mismatches
      reference = @baselines.first.identity
      (@baselines.drop(1) + [@candidate]).flat_map do |report|
        reference.filter_map do |key, value|
          { "field" => key, "baseline" => value, report.label => report.identity[key] } unless report.identity[key] == value
        end
      end
    end

    def workload_results
      @baselines.first.workloads.keys.sort.map { |name| judge(name) }
    end

    def judge(name)
      base = @baselines.map { |b| b.workloads[name] }
      cand = @candidate.workloads[name]
      return result(name, "incomparable", "missing from a baseline or the candidate") if cand.nil? || base.any?(&:nil?)
      return result(name, "incomparable", "fixture sha256 differs") if ([cand] + base).map { |w| w[:sha256] }.uniq.size > 1

      measure(name, base, cand)
    end

    def measure(name, base, cand)
      medians = base.map { |w| w[:median_ns] }
      base_median = CheckRegression.median(medians)
      cand_median = cand[:median_ns]
      base_p95 = CheckRegression.p95(base.flat_map { |w| w[:samples] })
      stats = { "baseline_median_ns" => base_median, "candidate_median_ns" => cand_median,
                "ratio" => ((cand_median / base_median) - 1).round(4),
                "p95_ratio" => ((CheckRegression.p95(cand[:samples]) / base_p95) - 1).round(4) }
      budget = @policy.budget(@candidate.data["backend"], name)
      if budget
        return result(name, "inconclusive", "budget uncalibrated", stats) if budget.value?(nil)

        verdict = check_budget(name, budget, cand, stats)
        return verdict if verdict
      end

      reason = inconclusive_reason(base, cand, medians, base_median)
      return result(name, "inconclusive", reason, stats) if reason
      return result(name, "ok", "within alert ratio", stats) if stats["ratio"] <= @policy.alert_ratio

      alert(name, stats, cand_median - base_median)
    end

    def check_budget(name, budget, cand, stats)
      metrics = cand[:metrics].merge("median_ms" => cand[:median_ns] / NS_PER_MS)
      exceeded = budget.compact.filter_map do |key, limit|
        value = metrics.fetch(key.delete_prefix("max_"))
        raise Malformed, "missing measurement for #{name}: #{key}" if value.nil? && @baselines.empty?

        "#{key} exceeded (#{value} > #{limit})" if value && value > limit
      end
      return result(name, "over_budget", exceeded.join(", "), stats.merge("blocking_eligible" => true)) unless exceeded.empty?
      return result(name, "inconclusive", "budget uncalibrated", stats) if budget.value?(nil)
      return unless metrics.value?(nil)

      result(name, "inconclusive", "missing budget measurement", stats)
    end

    def alert(name, stats, delta_ns)
      floor = @policy.floor_ns(name)
      return result(name, "inconclusive", "absolute floor uncalibrated", stats) if floor.nil?
      return result(name, "alert", "below absolute floor", stats.merge("blocking_eligible" => false)) if delta_ns < floor

      result(name, "alert", "exceeds alert ratio and absolute floor; needs independent rerun",
             stats.merge("blocking_eligible" => true))
    end

    def inconclusive_reason(base, cand, medians, base_median)
      return "fewer than #{@policy.min_samples} samples" if ([cand] + base).any? { |w| w[:samples].size < @policy.min_samples }
      return "fewer than #{@policy.min_baseline_runs} baseline runs" if base.size < @policy.min_baseline_runs
      return "noise bound uncalibrated" if @policy.noise_bound.nil?

      spread = (medians.max - medians.min) / base_median
      "baseline spread #{spread.round(4)} exceeds noise bound #{@policy.noise_bound}" if spread > @policy.noise_bound
    end

    def result(name, verdict, reason, stats = {})
      { "workload" => name, "verdict" => verdict, "reason" => reason }.merge(stats)
    end
  end

  def self.load_json(path)
    JSON.parse(File.read(path))
  rescue JSON::ParserError, SystemCallError => e
    raise Malformed, "#{path}: #{e.message}"
  end

  def self.exit_status(verdicts, policy, budgets_only: false)
    return 3 if verdicts["identity_mismatches"].any? || verdicts["summary"].key?("incomparable")
    return verdicts["summary"].key?("over_budget") ? 1 : 0 if budgets_only
    return 0 unless policy.blocking?

    blocked = verdicts["workloads"].any? { |w| w["verdict"] == "inconclusive" || w["blocking_eligible"] }
    blocked ? 1 : 0
  end

  def self.run(argv, out: $stdout, err: $stderr)
    baselines = []
    options = { policy: DEFAULT_POLICY }
    parser = OptionParser.new do |o|
      o.banner = "Usage: check_regression.rb (--baseline FILE ... | --budgets-only) --candidate FILE [options]"
      o.on("--budgets-only", "Enforce absolute ceilings without a baseline") { options[:budgets_only] = true }
      o.on("--baseline FILE", "Baseline report; repeat for repeated baseline runs") { |v| baselines << v }
      o.on("--candidate FILE", "Candidate report") { |v| options[:candidate] = v }
      o.on("--policy FILE", "Policy file (default bench/performance-policy.json)") { |v| options[:policy] = v }
      o.on("--output FILE", "Also write the verdict JSON here") { |v| options[:output] = v }
      o.on("--summary-json FILE", "Write candidate trend measurements here") { |v| options[:summary] = v }
    end
    parser.parse!(argv.dup)
    if options[:budgets_only]
      raise Malformed, "--budgets-only requires --candidate and excludes --baseline" if options[:candidate].nil? || baselines.any?
    elsif baselines.empty? || options[:candidate].nil?
      raise Malformed, "--baseline and --candidate are required"
    end

    policy = Policy.new(load_json(options[:policy]))
    reports = baselines.map { |p| Report.new(load_json(p), p) }
    candidate = Report.new(load_json(options[:candidate]), options[:candidate])
    verdicts = Comparison.new(reports, candidate, policy).call
    json = JSON.pretty_generate(verdicts)
    File.write(options[:summary], JSON.pretty_generate(candidate.trend_summary)) if options[:summary]
    File.write(options[:output], json) if options[:output]
    out.puts json
    exit_status(verdicts, policy, budgets_only: options[:budgets_only])
  rescue Malformed, OptionParser::ParseError, SystemCallError => e
    err.puts "check_regression: #{e.message}"
    2
  end
end

exit CheckRegression.run(ARGV) if $PROGRAM_NAME == __FILE__
