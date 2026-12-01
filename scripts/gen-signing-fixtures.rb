#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates protocol-1.3 signing fixtures with mixlib-authentication 3.0.10.
# Run from the repository root:
#
#   ruby scripts/gen-signing-fixtures.rb
#
# The fixture file is checked in; tests never need Ruby.

require "json"
require "openssl"
require "mixlib/authentication/signedheaderauth"

root = File.expand_path("..", __dir__)
key = OpenSSL::PKey::RSA.new(File.read(File.join(root, "tests/fixtures/signing/key.pem")))

cases = [
  {
    "method" => "GET",
    "path" => "/organizations/e2e/nodes/web1",
    "body" => "",
    "timestamp" => "2026-12-01T12:34:56Z",
    "user_id" => "pivotal",
    "api_version" => "2",
  },
  {
    "method" => "POST",
    "path" => "/organizations/e2e/nodes",
    "body" => '{"name":"web1"}',
    "timestamp" => "2026-12-01T12:34:56Z",
    "user_id" => "pivotal",
    "api_version" => "2",
  },
  {
    "method" => "PUT",
    "path" => "/organizations/e2e/data/my_bag/caf%C3%A9",
    "body" => '{"id":"café"}',
    "timestamp" => "2026-12-01T12:34:56Z",
    "user_id" => "pivotal",
    "api_version" => "2",
  },
  {
    "method" => "GET",
    "path" => "/organizations/e2e//nodes/web1/",
    "body" => "",
    "timestamp" => "2026-12-01T12:34:56Z",
    "user_id" => "pivotal",
    "api_version" => "2",
  },
]

cases.each do |example|
  signing = Mixlib::Authentication::SignedHeaderAuth.signing_object(
    http_method: example["method"].downcase.to_sym,
    path: example["path"],
    body: example["body"],
    timestamp: example["timestamp"],
    user_id: example["user_id"],
    headers: { "X-Ops-Server-API-Version" => example["api_version"] },
    proto_version: "1.3"
  )
  example["headers"] = signing.sign(key).transform_keys(&:to_s)
end

path = File.join(root, "tests/fixtures/signing/cases.json")
File.write(path, JSON.pretty_generate(cases) + "\n")
puts "wrote #{path} (#{cases.length} cases)"
