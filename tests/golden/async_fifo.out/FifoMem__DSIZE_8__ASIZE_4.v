// FifoMem::<8, 4>  (src/root.wire)
`timescale 1ns / 1ns
module FifoMem__DSIZE_8__ASIZE_4 (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    input wire we,
    input wire [3:0] waddr,
    input wire [7:0] wdata,
    input wire [3:0] raddr,
    output wire [7:0] rdata
);
    reg [7:0] words [0:15];
    always @(posedge wclk) begin
        if (we ? 1'b1 : 1'b0) words[waddr] <= wdata;
    end
    assign rdata = words[raddr];
    /* verilator lint_on SYNCASYNCNET */
endmodule
