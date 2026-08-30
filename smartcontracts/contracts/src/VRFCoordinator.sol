// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

// Remove console import, we don't need it in the main contract
// import "forge-std/console.sol";

interface IVRFConsumer {
    function rawFulfillRandomNumbers(
        uint256 requestId,
        uint256[] calldata randomNumbers
    ) external;
}

/**
 * @title VRFCoordinator
 * @notice Enhanced VRF Coordinator with proof verification
 * @dev Implements a simplified proof verification mechanism
 */
contract VRFCoordinator {
    event RequestRaised(
        uint256 indexed requestId,
        address indexed requester,
        uint32 numNumbers,
        uint256 clientSeed
    );
    event RequestFulfilled(uint256 indexed requestId);

    uint256 private constant MAX_NUMBERS = 255;
    uint256 private requestCounter;
    mapping(uint256 => address) public requestToSender;
    mapping(uint256 => uint256) private requestToSeed;
    mapping(uint256 => bool) public fulfilled;

    // Backend's address and public key hash that's authorized to fulfill VRF requests
    address public backend;
    bytes32 public backendPubKeyHash;
    
    constructor(address _backend, bytes32 _backendPubKeyHash) {
        require(_backend != address(0), "Invalid backend address");
        require(_backendPubKeyHash != bytes32(0), "Invalid public key hash");
        backend = _backend;
        backendPubKeyHash = _backendPubKeyHash;
    }

    /**
     * @notice Request random numbers
     * @param numNumbers Number of random values to generate
     * @param clientSeed Client-provided seed for added randomness
     * @return id Unique request identifier
     */
    function requestRandomNumbers(
        uint32 numNumbers,
        uint256 clientSeed
    ) external returns (uint256 id) {
        require(numNumbers > 0 && numNumbers <= MAX_NUMBERS, "bad count");
        id = ++requestCounter;
        requestToSender[id] = msg.sender;
        requestToSeed[id] = clientSeed;
        emit RequestRaised(id, msg.sender, numNumbers, clientSeed);
    }

    /**
     * @notice Get client seed for a request
     * @param requestId ID of the request
     * @return Client seed for the request
     */
    function getClientSeed(uint256 requestId) public view returns (uint256) {
        return requestToSeed[requestId];
    }

    /**
     * @notice Fulfill a random number request with proof
     * @param requestId ID of the request to fulfill
     * @param randomNumbers Array of random values
     * @param proof Cryptographic proof that the randomness is derived from the client seed
     */
    function fulfillRequest(
        uint256 requestId,
        uint256[] calldata randomNumbers,
        bytes calldata proof
    ) external {
        require(msg.sender == backend, "unauthorized");
        address consumer = requestToSender[requestId];
        require(consumer != address(0), "unknown id");
        require(!fulfilled[requestId], "already fulfilled");
        
        // Verify the proof
        // The proof should be a signature of hash(requestId + clientSeed + randomNumbers)
        bytes32 dataHash = keccak256(abi.encode(
            requestId, 
            getClientSeed(requestId), 
            randomNumbers
        ));
        
        // Verify proof
        require(verifyProof(dataHash, proof), "invalid proof");
        
        fulfilled[requestId] = true;
        IVRFConsumer(consumer).rawFulfillRandomNumbers(requestId, randomNumbers);
        emit RequestFulfilled(requestId);
    }
    
    /**
     * @notice Internal function to verify the proof
     * @param dataHash Hash of the data being verified
     * @param proof Proof to verify
     * @return Whether the proof is valid
     */
    function verifyProof(bytes32 dataHash, bytes calldata proof) internal view returns (bool) {
        // Extract the signer from the proof using ecrecover
        require(proof.length == 65, "invalid proof length");
        
        bytes32 r;
        bytes32 s;
        uint8 v;
        
        assembly {
            // First 32 bytes of proof is r
            r := calldataload(proof.offset)
            // Next 32 bytes is s
            s := calldataload(add(proof.offset, 32))
            // Last byte is v
            v := byte(0, calldataload(add(proof.offset, 64)))
        }
        
        // Fix v for Ethereum signatures
        if (v < 27) {
            v += 27;
        }

        // Reject signatures whose s value lies in the upper half of the curve order. Every ECDSA
        // signature has a second, equally valid encoding, and rejecting the high-s form makes the
        // accepted proof for a given fulfillment unique.
        require(
            uint256(s) <= 0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF5D576E7357A4501DDFE92F46681B20A0,
            "invalid proof s value"
        );

        // Recover the signer's address
        address signer = ecrecover(dataHash, v, r, s);

        // ecrecover returns the zero address when the signature is malformed. Reject that case
        // explicitly instead of comparing the hash of the zero address against the stored value.
        if (signer == address(0)) {
            return false;
        }

        // Hash the signer's address to compare with stored public key hash
        bytes32 signerHash = keccak256(abi.encodePacked(signer));
        
        // Check if the signer's hash matches the stored backend public key hash
        return signerHash == backendPubKeyHash;
    }
    
    /**
     * @notice Update backend address and public key hash
     * @param newBackend New backend address
     * @param newBackendPubKeyHash New backend public key hash
     */
    function updateBackend(address newBackend, bytes32 newBackendPubKeyHash) external {
        require(msg.sender == backend, "only current backend");
        require(newBackend != address(0), "Invalid backend address");
        require(newBackendPubKeyHash != bytes32(0), "Invalid public key hash");
        backend = newBackend;
        backendPubKeyHash = newBackendPubKeyHash;
    }
}
