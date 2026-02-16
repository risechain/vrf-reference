// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {VRFCoordinatorV2} from "../src/VRFCoordinatorV2.sol";

contract FulfillRandomNumberScript is Script {
    function run() public {
        // Get the VRF Coordinator address from environment variable
        address vrfAddress = vm.envAddress("VRF_ADDRESS");
        uint256 requestId = vm.envUint("REQUEST_ID");
        // Get the private key for signing
        uint256 backendPrivateKey = vm.envUint("PRIVATE_KEY");
        
        console.log("Fulfilling random number request ID:", requestId);
        console.log("VRF Coordinator address:", vrfAddress);
        
        // Create instance of VRFCoordinatorV2
        VRFCoordinatorV2 coordinator = VRFCoordinatorV2(vrfAddress);
        
        // Get the client seed from the stored request
        uint256 clientSeed = coordinator.getClientSeed(requestId);
        console.log("Client seed for request:", clientSeed);
        
        // Create some random numbers to fulfill with
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = uint256(keccak256(abi.encodePacked(block.timestamp, block.prevrandao, msg.sender)));
        
        console.log("Random number generated:", randomNumbers[0]);
        
        // Create the proof by signing the data hash
        bytes32 dataHash = keccak256(abi.encode(
            requestId,
            clientSeed,
            randomNumbers
        ));
        
        // Sign the data hash with the backend private key
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(backendPrivateKey, dataHash);
        bytes memory proof = abi.encodePacked(r, s, v);
        
        console.log("Proof generated for verification");
        
        // Start broadcasting transaction
        vm.startBroadcast();
        
        // Fulfill the request with the proof
        coordinator.fulfillRequest(requestId, randomNumbers, proof);
        
        // Stop broadcasting
        vm.stopBroadcast();
        
        console.log("Request successfully fulfilled!");
    }
}
