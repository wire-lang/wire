`timescale 1ns / 1ns
module FifoMem__DSIZE_8__ASIZE_4 (
    /* verilator lint_off SYNCASYNCNET */
    input wire wclk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire wrst_n,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire we,
    input wire [3:0] waddr,
    input wire [7:0] wdata,
    input wire [3:0] raddr,
    output wire [7:0] rdata
);
    reg [7:0] words [0:15];
    wire [3:0] raddr_in_wr_y;
    wire [7:0] DomainCast_0_t0 = words[raddr_in_wr_y];
    wire [7:0] DomainCast_0_y;
    always @(posedge wclk) begin
        if (we ? 1'b1 : 1'b0) words[waddr] <= wdata;
    end
    domain_cast #(.W(4)) raddr_in_wr (.x(raddr), .y(raddr_in_wr_y));
    domain_cast #(.W(8)) DomainCast_0 (.x(DomainCast_0_t0), .y(DomainCast_0_y));
    assign rdata = DomainCast_0_y;
    /* verilator lint_on SYNCASYNCNET */
endmodule
