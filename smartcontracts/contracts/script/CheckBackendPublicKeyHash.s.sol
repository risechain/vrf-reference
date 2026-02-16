// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {VRFCoordinatorV2} from "../src/VRFCoordinatorV2.sol";

contract CheckBackendPublicKeyHashScript is Script {
    function run() public {
        // Use the hardcoded staging VRF coordinator address since the env var may not be passed correctly
        // This is the address from .env.staging
        address vrfAddress = 0xFaD990D66102790B032A26946f64ec635971e947;
        
        console.log("Checking backend configuration for VRF at:", vrfAddress);
        
        // Create instance of VRFCoordinatorV2
        VRFCoordinatorV2 vrf = VRFCoordinatorV2(vrfAddress);
        
        // Get the current backend address and public key hash
        address currentBackend = vrf.backend();
        bytes32 currentPubKeyHash = vrf.backendPubKeyHash();
        
        console.log("Current backend address:", currentBackend);
        console.log("Current backend public key hash:", vm.toString(currentPubKeyHash));
        
        // Use the private key from .env - we're using a constant for testing
        string memory privateKey = "0xa48c8070e61d4e8d504991ee6bbd4bc75cb91d2bfdfe9b00e81c422ffeca95f2";
        address ourWallet = vm.addr(vm.parseUint(privateKey));
        
        console.log("\nOur wallet address from PRIVATE_KEY:", ourWallet);
        
        // Check if our wallet matches the backend address
        if (ourWallet == currentBackend) {
            console.log("SUCCESS: Our wallet address MATCHES the backend address");
        } else {
            console.log("FAIL: Our wallet address DOES NOT MATCH the backend address");
        }
        
        // Compute the expected public key hash from our wallet
        address signer = ourWallet;
        bytes32 signerHash = keccak256(abi.encodePacked(signer));
        
        console.log("\nComputed public key hash from our wallet:", vm.toString(signerHash));
        
        // Check if our computed hash matches the contract's stored hash
        if (signerHash == currentPubKeyHash) {
            console.log("SUCCESS: Our public key hash MATCHES the stored hash");
        } else {
            console.log("FAIL: Our public key hash DOES NOT MATCH the stored hash");
            console.log("This is likely why transactions are failing!");
        }
    }
}
