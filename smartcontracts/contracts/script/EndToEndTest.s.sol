// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "../lib/forge-std/src/Script.sol";
import {VRFCoordinatorV2} from "../src/VRFCoordinatorV2.sol";
import {DiceGame} from "../src/DiceGame.sol";

contract EndToEndTestScript is Script {
    function run() public {
        // Get contract addresses from environment
        address vrfAddress = vm.envAddress("VRF_ADDRESS");
        address diceGameAddress = vm.envAddress("DICE_GAME_ADDRESS");
        
        // Create contract instances
        VRFCoordinatorV2 coordinator = VRFCoordinatorV2(vrfAddress);
        DiceGame diceGame = DiceGame(diceGameAddress);
        
        // Get backend address for confirmation
        address backend = coordinator.backend();
        console.log("Authorized backend address in contract:", backend);
        console.log("Your current broadcasting address:", msg.sender);
        
        // Get the backend public key hash for verification
        bytes32 backendPubKeyHash = coordinator.backendPubKeyHash();
        console.log("Backend public key hash:", vm.toString(backendPubKeyHash));
        
        // Get private key for signing - must match the public key hash in the contract
        uint256 privateKey = vm.envUint("PRIVATE_KEY");
        
        uint256 requestId;
        
        vm.startBroadcast();
        
        // Step 1: Make a request from DiceGame
        console.log("Step 1: Requesting a random number from DiceGame...");
        requestId = diceGame.rollDice();
        console.log("Request created with ID:", requestId);
        
        // Get the client seed that was stored for this request
        uint256 clientSeed = coordinator.getClientSeed(requestId);
        console.log("Client seed for request:", clientSeed);
        
        // Step 2: Fulfill the request (this will only work if msg.sender is the authorized backend)
        console.log("Step 2: Fulfilling the request...");
        
        // Generate a random number
        uint256[] memory randomNumbers = new uint256[](1);
        randomNumbers[0] = uint256(keccak256(abi.encodePacked(block.timestamp, block.prevrandao, msg.sender)));
        console.log("Generated random number:", randomNumbers[0]);
        
        // Create proof by signing the data hash
        bytes32 dataHash = keccak256(abi.encode(
            requestId,
            clientSeed,
            randomNumbers
        ));
        
        // Sign the data hash with the backend private key
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(privateKey, dataHash);
        bytes memory proof = abi.encodePacked(r, s, v);
        
        console.log("Proof generated for verification");
        
        // Fulfill the request with the proof
        coordinator.fulfillRequest(requestId, randomNumbers, proof);
        console.log("Request fulfilled!");
        
        // Step 3: Verify request was marked as fulfilled
        bool fulfilled = coordinator.fulfilled(requestId);
        console.log("Request is marked as fulfilled:", fulfilled);
        
        vm.stopBroadcast();
    }
}
