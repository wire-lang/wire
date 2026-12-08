`timescale 1ns / 1ns
module LaneRam__WIDTH_8__ADDR_WIDTH_9 (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire write,
    input wire [8:0] write_addr,
    input wire [7:0] write_data,
    input wire read,
    input wire [8:0] read_addr,
    output wire [7:0] read_data
);
    reg [7:0] bank_0 [0:511];
    integer bank_0_i;
    initial begin
        for (bank_0_i = 0; bank_0_i < 512; bank_0_i = bank_0_i + 1) begin
            bank_0[bank_0_i] = 8'd0;
        end
    end
    reg [7:0] word_0;
    initial word_0 = 8'd0;
    wire selected_0 = 1'b1;
    always @(posedge clk) begin
        word_0 <= read ? bank_0[read_addr] : word_0;
    end
    always @(posedge clk) begin
        if (write & selected_0 ? 1'b1 : 1'b0) bank_0[write_addr] <= write_data;
    end
    assign read_data = word_0;
endmodule
