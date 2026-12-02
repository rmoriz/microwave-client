#!/usr/bin/env ruby
require "base64"
require "json"
require "openssl"
require "yaml"
require "chef/encrypted_data_bag_item"

root = File.expand_path("../fixtures/encrypted-data-bags", __dir__)
Dir.mkdir(root) unless Dir.exist?(root)

short = "supersekret_from_file"
long = "\x00 \t" + ("0123456789abcdef" * 8) + " \n\x00"
File.binwrite(File.join(root, "secret-short.txt"), short)
File.binwrite(File.join(root, "secret-long.txt"), long)

plain = {
  "id" => "sample",
  "string" => "hello world",
  "number" => 42,
  "boolean" => true,
  "nothing" => nil,
  "array" => [1, "two", false],
  "nested" => {"a" => 1, "b" => ["c"]},
}

def load_secret(path)
  Chef::EncryptedDataBagItem.load_secret(path)
end

short_secret = load_secret(File.join(root, "secret-short.txt"))
long_secret = load_secret(File.join(root, "secret-long.txt"))
Chef::Config[:data_bag_decrypt_minimum_version] = 0

[1, 2, 3].each do |version|
  Chef::Config[:data_bag_encrypt_version] = version
  item = Chef::EncryptedDataBagItem.encrypt_data_bag_item(plain, short_secret)
  File.write(File.join(root, "v#{version}.json"), JSON.pretty_generate(item) + "\n")
end

Chef::Config[:data_bag_encrypt_version] = 3
long_item = Chef::EncryptedDataBagItem.encrypt_data_bag_item(plain, long_secret)
File.write(File.join(root, "v3-long-secret.json"), JSON.pretty_generate(long_item) + "\n")

v2 = JSON.parse(File.read(File.join(root, "v2.json")))
hmac = Base64.decode64(v2["string"]["hmac"])
hmac.setbyte(0, hmac.getbyte(0) ^ 0xff)
v2["string"]["hmac"] = Base64.strict_encode64(hmac)
File.write(File.join(root, "tampered-v2.json"), JSON.pretty_generate(v2) + "\n")

v3 = JSON.parse(File.read(File.join(root, "v3.json")))
v3["string"]["auth_tag"] = Base64.strict_encode64("\x00" * 16)
File.write(File.join(root, "tampered-v3.json"), JSON.pretty_generate(v3) + "\n")

# Version 0: a YAML envelope in a bare string. Chef does not auto-detect it.
cipher = OpenSSL::Cipher.new("aes-256-cbc")
cipher.encrypt
cipher.pkcs5_keyivgen(short_secret)
yaml = {"foo" => "bar"}.to_yaml
encrypted = cipher.update(yaml) + cipher.final
File.write(
  File.join(root, "v0.json"),
  JSON.pretty_generate({"id" => "legacy", "value" => Base64.encode64(encrypted)}) + "\n",
)

# Fixed nonce for the v3 byte-compatibility test.
iv = "0123456789ab"
fixed = Chef::EncryptedDataBagItem::Encryptor.new(
  "hello",
  short_secret,
  Base64.strict_encode64(iv),
).for_encrypted_item
File.write(
  File.join(root, "v3-fixed.json"),
  JSON.pretty_generate({"id" => "fixed", "value" => fixed}) + "\n",
)
