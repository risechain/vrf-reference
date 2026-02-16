// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";

contract CheckTransactionStatusScript is Script {
    function run() public {
        string memory txHash = "0x18ac481903dcb5b2bbcd5b9568367f1fcf3d098f67732228a20be9b8a12a0fc7";
        string memory rpcUrl = "https://staging.riselabs.xyz/";
        
        console.log("Checking transaction status for:", txHash);
        console.log("Using RPC URL:", rpcUrl);
        
        string[] memory inputs = new string[](6);
        inputs[0] = "curl";
        inputs[1] = "-X";
        inputs[2] = "POST";
        inputs[3] = rpcUrl;
        inputs[4] = "-H";
        inputs[5] = string.concat(
            "Content-Type: application/json",
            " --data '{\"jsonrpc\":\"2.0\",\"method\":\"eth_getTransactionReceipt\",\"params\":[\"",
            txHash,
            "\"],\"id\":1}'"
        );
        
        bytes memory result = vm.ffi(inputs);
        string memory output = string(result);
        
        console.log("\nTransaction Receipt Result:");
        console.log(output);
    }
}
