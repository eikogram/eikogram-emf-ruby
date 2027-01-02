# frozen_string_literal: true

require "digest"
require "json"
require "eikogram/emf"

module SerializationManifest
  ROOT = File.expand_path("../fixtures", __dir__)
  PATH = File.join(ROOT, "canonical_sha256.json")

  module_function

  def digest(model)
    Digest::SHA256.hexdigest(Eikogram::Emf.serialize(model, canonical: true))
  end

  def capture
    Dir.glob("**/*.{emf,wmf}", base: ROOT).to_h do |path|
      model = parse(path)
      [path, model ? yield(model, path) : "format_error"]
    end
  end

  def parse(path)
    Eikogram::Emf.parse_file(File.join(ROOT, path))
  rescue Eikogram::Emf::FormatError
    # Two damaged inputs have no model. Only the fixture inventory may declare them.
    raise unless rejected_paths.include?(path)

    nil
  end

  def rejected_paths
    inventory = JSON.parse(File.read(File.join(ROOT, "manifest.json")))
    inventory.fetch("fixtures").filter_map do |entry|
      entry.fetch("path").delete_prefix("spec/fixtures/") if entry.fetch("outcome") == "format_error"
    end
  end
end

if $PROGRAM_NAME == __FILE__
  hashes = SerializationManifest.capture { |model| SerializationManifest.digest(model) }
  output = JSON.pretty_generate(hashes)
  if ARGV == ["--write"]
    File.write(SerializationManifest::PATH, "#{output}\n")
  else
    puts output
  end
end
